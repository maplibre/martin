//! OGC API - Maps rendered from `MapLibre` styles, off a [`Cassette`] of what the styles point at.
#![cfg(feature = "test-ogc-maps")]

use std::fmt::Write as _;

use indoc::formatdoc;
use martin_e2e_tests::{
    Cassette, Martin, TestResponse, assert_image_matches, fixture, mbtiles_fixture, mbtiles_from_sql, temp_dir,
};
use mlt_core::encoder::{EncoderConfig, Network, Profile};
use mlt_core::geo_types::{Geometry, Point};
use mlt_core::{PropKind, PropValue, TileLayer};
use rstest::rstest;

/// The image format and size of a map, and the type, CRS and area its headers state, `-` for a missing header.
fn map_description(response: &TestResponse) -> String {
    format!(
        "{:?} {:?}\nContent-Type: {}\nContent-Crs: {}\nContent-Bbox: {}",
        response.image_format(),
        response.image_size(),
        response.header("content-type").unwrap_or("-"),
        response.header("content-crs").unwrap_or("-"),
        response.header("content-bbox").unwrap_or("-"),
    )
}

#[tokio::test]
async fn a_style_map_shows_the_whole_world_by_default() {
    let cassette = Cassette::serving(&["demotiles.maplibre.org"]).await;
    let maplibre_demo = cassette.style(fixture("styles/maplibre_demo.json"));
    let maplibre_demo = maplibre_demo.display();
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            styles:
              rendering:
                enabled: true
                workers: 1
              sources:
                maplibre_demo: {maplibre_demo}
        "})
        .start()
        .await
        .expect("martin starts");

    let response = martin.get("/ogc/styles/maplibre_demo/map").await;
    assert_eq!(response.status(), 200, "{}", response.text());
    insta::assert_snapshot!(map_description(&response), @"
    Png (1024, 1024)
    Content-Type: image/png
    Content-Crs: http://www.opengis.net/def/crs/EPSG/0/3857
    Content-Bbox: -20037508.34278928,-20037508.34278928,20037508.34278928,20037508.34278928
    ");
    martin.stop().await;
    cassette.assert_no_misses();
}

#[tokio::test]
async fn a_style_map_frames_the_bbox_it_is_asked_for() {
    let cassette = Cassette::serving(&["demotiles.maplibre.org"]).await;
    let maplibre_demo = cassette.style(fixture("styles/maplibre_demo.json"));
    let maplibre_demo = maplibre_demo.display();
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            styles:
              rendering:
                enabled: true
                workers: 1
              sources:
                maplibre_demo: {maplibre_demo}
        "})
        .start()
        .await
        .expect("martin starts");

    let response = martin
        .get("/ogc/styles/maplibre_demo/map?bbox=-10,35,30,60&width=800")
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    insta::assert_snapshot!(map_description(&response), @"
    Png (800, 761)
    Content-Type: image/png
    Content-Crs: http://www.opengis.net/def/crs/EPSG/0/3857
    Content-Bbox: -1113273.8151968666,4163881.144064294,3339663.6310623386,8399737.889818363
    ");
    assert_image_matches(fixture("ogc_maps/europe.png"), response.body());
    martin.stop().await;
    cassette.assert_no_misses();
}

#[tokio::test]
async fn a_style_map_centers_on_a_point_at_a_scale() {
    let cassette = Cassette::serving(&["demotiles.maplibre.org"]).await;
    let maplibre_demo = cassette.style(fixture("styles/maplibre_demo.json"));
    let maplibre_demo = maplibre_demo.display();
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            styles:
              rendering:
                enabled: true
                workers: 1
              sources:
                maplibre_demo: {maplibre_demo}
        "})
        .start()
        .await
        .expect("martin starts");

    let response = martin
        .get("/ogc/styles/maplibre_demo/map?center=13.4,52.5&scale-denominator=50000000&width=512&height=256")
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    insta::assert_snapshot!(map_description(&response), @"
    Png (512, 256)
    Content-Type: image/png
    Content-Crs: http://www.opengis.net/def/crs/EPSG/0/3857
    Content-Bbox: -2092318.823370133,5099041.723891589,5075681.176629866,8683041.723891588
    ");
    martin.stop().await;
    cassette.assert_no_misses();
}

#[tokio::test]
async fn a_style_map_is_a_geotiff_placed_at_its_area() {
    let cassette = Cassette::serving(&["demotiles.maplibre.org"]).await;
    let maplibre_demo = cassette.style(fixture("styles/maplibre_demo.json"));
    let maplibre_demo = maplibre_demo.display();
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            styles:
              rendering:
                enabled: true
                workers: 1
              sources:
                maplibre_demo: {maplibre_demo}
        "})
        .start()
        .await
        .expect("martin starts");

    let response = martin
        .get_with_headers(
            "/ogc/styles/maplibre_demo/map?bbox=-10,35,30,60&width=400",
            &[("Accept", "image/tiff")],
        )
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    let mut geotiff = tiff::decoder::Decoder::new(std::io::Cursor::new(response.body())).expect("a TIFF");
    insta::assert_snapshot!(format!(
        "{}\nContent-Bbox: {}\n{:?}\n{:?}\nExtraSamples: {:?}\nModelPixelScale: {:?}\nModelTiepoint: {:?}\nGeoKeyDirectory: {:?}",
        response.header("content-type").expect("a Content-Type header"),
        response.header("content-bbox").expect("a Content-Bbox header"),
        geotiff.dimensions().expect("dimensions"),
        geotiff.colortype().expect("a color type"),
        geotiff.get_tag_u16_vec(tiff::tags::Tag::ExtraSamples).expect("extra samples"),
        geotiff.get_tag_f64_vec(tiff::tags::Tag::ModelPixelScaleTag).expect("a pixel scale"),
        geotiff.get_tag_f64_vec(tiff::tags::Tag::ModelTiepointTag).expect("a tie point"),
        geotiff.get_tag_u16_vec(tiff::tags::Tag::GeoKeyDirectoryTag).expect("geo keys"),
    ), @"
    image/tiff; application=geotiff
    Content-Bbox: -1113194.9079327364,4161173.2173294662,3339584.7237982084,8402445.81655319
    (400, 381)
    RGBA(8)
    ExtraSamples: [2]
    ModelPixelScale: [11131.949079327362, 11131.949079327362, 0.0]
    ModelTiepoint: [0.0, 0.0, 0.0, -1113194.9079327364, 8402445.81655319, 0.0]
    GeoKeyDirectory: [1, 1, 0, 3, 1024, 0, 1, 1, 1025, 0, 1, 1, 3072, 0, 1, 3857]
    ");
    martin.stop().await;
    cassette.assert_no_misses();
}

#[tokio::test]
async fn a_style_map_skips_tiff_when_accept_refuses_it() {
    let cassette = Cassette::serving(&["demotiles.maplibre.org"]).await;
    let maplibre_demo = cassette.style(fixture("styles/maplibre_demo.json"));
    let maplibre_demo = maplibre_demo.display();
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            styles:
              rendering:
                enabled: true
                workers: 1
              sources:
                maplibre_demo: {maplibre_demo}
        "})
        .start()
        .await
        .expect("martin starts");

    let response = martin
        .get_with_headers(
            "/ogc/styles/maplibre_demo/map?width=256",
            &[("Accept", "image/tiff;q=0, image/png")],
        )
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    insta::assert_snapshot!(map_description(&response), @"
    Png (256, 256)
    Content-Type: image/png
    Content-Crs: http://www.opengis.net/def/crs/EPSG/0/3857
    Content-Bbox: -10018754.171394626,-10018754.171394626,10018754.171394626,10018754.171394626
    ");
    martin.stop().await;
    cassette.assert_no_misses();
}

#[tokio::test]
async fn a_style_map_png_has_an_alpha_channel() {
    let cassette = Cassette::serving(&["demotiles.maplibre.org"]).await;
    let maplibre_demo = cassette.style(fixture("styles/maplibre_demo.json"));
    let maplibre_demo = maplibre_demo.display();
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            styles:
              rendering:
                enabled: true
                workers: 1
              sources:
                maplibre_demo: {maplibre_demo}
        "})
        .start()
        .await
        .expect("martin starts");

    let response = martin.get("/ogc/styles/maplibre_demo/map?width=256").await;
    assert_eq!(response.status(), 200, "{}", response.text());
    let png = png::Decoder::new(std::io::Cursor::new(response.body()))
        .read_info()
        .expect("a PNG");
    insta::assert_snapshot!(format!("{:?} {:?}", png.info().color_type, png.info().bit_depth), @"Rgba Eight");
    martin.stop().await;
    cassette.assert_no_misses();
}

#[tokio::test]
async fn a_style_map_is_a_jpeg_when_accept_asks_for_one() {
    let cassette = Cassette::serving(&["demotiles.maplibre.org"]).await;
    let maplibre_demo = cassette.style(fixture("styles/maplibre_demo.json"));
    let maplibre_demo = maplibre_demo.display();
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            styles:
              rendering:
                enabled: true
                workers: 1
              sources:
                maplibre_demo: {maplibre_demo}
        "})
        .start()
        .await
        .expect("martin starts");

    let response = martin
        .get_with_headers("/ogc/styles/maplibre_demo/map?width=256", &[("Accept", "image/jpeg")])
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    insta::assert_snapshot!(map_description(&response), @"
    Jpeg (256, 256)
    Content-Type: image/jpeg
    Content-Crs: http://www.opengis.net/def/crs/EPSG/0/3857
    Content-Bbox: -10018754.171394626,-10018754.171394626,10018754.171394626,10018754.171394626
    ");
    insta::assert_snapshot!(response.header("vary").unwrap_or("-"), @"accept, Origin, Access-Control-Request-Method, Access-Control-Request-Headers");
    martin.stop().await;
    cassette.assert_no_misses();
}

#[tokio::test]
async fn a_style_map_smaller_than_zoom_0_shows_the_center_of_the_world_at_zoom_0() {
    let cassette = Cassette::serving(&["demotiles.maplibre.org"]).await;
    let maplibre_demo = cassette.style(fixture("styles/maplibre_demo.json"));
    let maplibre_demo = maplibre_demo.display();
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            styles:
              rendering:
                enabled: true
                workers: 1
              sources:
                maplibre_demo: {maplibre_demo}
        "})
        .start()
        .await
        .expect("martin starts");

    let response = martin.get("/ogc/styles/maplibre_demo/map?width=256").await;
    assert_eq!(response.status(), 200, "{}", response.text());
    insta::assert_snapshot!(map_description(&response), @"
    Png (256, 256)
    Content-Type: image/png
    Content-Crs: http://www.opengis.net/def/crs/EPSG/0/3857
    Content-Bbox: -10018754.171394626,-10018754.171394626,10018754.171394626,10018754.171394626
    ");
    assert_image_matches(fixture("ogc_maps/world_center_at_zoom_0.png"), response.body());
    martin.stop().await;
    cassette.assert_no_misses();
}

#[tokio::test]
async fn a_style_map_skips_the_formats_accept_refuses() {
    let cassette = Cassette::serving(&["demotiles.maplibre.org"]).await;
    let maplibre_demo = cassette.style(fixture("styles/maplibre_demo.json"));
    let maplibre_demo = maplibre_demo.display();
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            styles:
              rendering:
                enabled: true
                workers: 1
              sources:
                maplibre_demo: {maplibre_demo}
        "})
        .start()
        .await
        .expect("martin starts");

    let response = martin
        .get_with_headers(
            "/ogc/styles/maplibre_demo/map?width=256",
            &[("Accept", "image/jpeg;q=0, image/png")],
        )
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    insta::assert_snapshot!(map_description(&response), @"
    Png (256, 256)
    Content-Type: image/png
    Content-Crs: http://www.opengis.net/def/crs/EPSG/0/3857
    Content-Bbox: -10018754.171394626,-10018754.171394626,10018754.171394626,10018754.171394626
    ");
    martin.stop().await;
    cassette.assert_no_misses();
}

#[tokio::test]
async fn a_style_map_is_the_format_accept_weighs_highest() {
    let cassette = Cassette::serving(&["demotiles.maplibre.org"]).await;
    let maplibre_demo = cassette.style(fixture("styles/maplibre_demo.json"));
    let maplibre_demo = maplibre_demo.display();
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            styles:
              rendering:
                enabled: true
                workers: 1
              sources:
                maplibre_demo: {maplibre_demo}
        "})
        .start()
        .await
        .expect("martin starts");

    let response = martin
        .get_with_headers(
            "/ogc/styles/maplibre_demo/map?width=256",
            &[("Accept", "image/png;q=0.5, image/jpeg")],
        )
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    insta::assert_snapshot!(map_description(&response), @"
    Jpeg (256, 256)
    Content-Type: image/jpeg
    Content-Crs: http://www.opengis.net/def/crs/EPSG/0/3857
    Content-Bbox: -10018754.171394626,-10018754.171394626,10018754.171394626,10018754.171394626
    ");
    martin.stop().await;
    cassette.assert_no_misses();
}

#[tokio::test]
async fn a_style_map_in_no_format_accept_allows_is_not_acceptable() {
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            styles:
              rendering:
                enabled: true
                workers: 1
              sources:
                maplibre_demo: {maplibre_demo}
        ", maplibre_demo = fixture("styles/maplibre_demo.json").display()})
        .start()
        .await
        .expect("martin starts");

    let response = martin
        .get_with_headers(
            "/ogc/styles/maplibre_demo/map",
            &[("Accept", "image/png;q=0, application/json")],
        )
        .await;
    assert_eq!(response.status(), 406);
    insta::assert_snapshot!(response.text(), @"Accept header does not contain any supported map format");
    martin.stop().await;
}

#[tokio::test]
async fn a_scale_too_small_to_show_any_area_is_a_bad_request() {
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            styles:
              rendering:
                enabled: true
                workers: 1
              sources:
                maplibre_demo: {maplibre_demo}
        ", maplibre_demo = fixture("styles/maplibre_demo.json").display()})
        .start()
        .await
        .expect("martin starts");

    let response = martin
        .get("/ogc/styles/maplibre_demo/map?center=13.4,52.5&scale-denominator=1e-300")
        .await;
    assert_eq!(response.status(), 400);
    insta::assert_snapshot!(response.text(), @"Parameter scale-denominator has the invalid value 1e-300");
    martin.stop().await;
}

#[tokio::test]
async fn a_map_wider_than_zoom_0_shows_its_center_at_zoom_0() {
    let cassette = Cassette::serving(&["demotiles.maplibre.org"]).await;
    let maplibre_demo = cassette.style(fixture("styles/maplibre_demo.json"));
    let maplibre_demo = maplibre_demo.display();
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            styles:
              rendering:
                enabled: true
                workers: 1
              sources:
                maplibre_demo: {maplibre_demo}
        "})
        .start()
        .await
        .expect("martin starts");

    let response = martin
        .get(
            "/ogc/styles/maplibre_demo/map?bbox=-100000000,-100000000,100000000,100000000&bbox-crs=EPSG:3857&width=256",
        )
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    insta::assert_snapshot!(map_description(&response), @"
    Png (256, 256)
    Content-Type: image/png
    Content-Crs: http://www.opengis.net/def/crs/EPSG/0/3857
    Content-Bbox: -10018754.171394626,-10018754.171394626,10018754.171394626,10018754.171394626
    ");
    martin.stop().await;
    cassette.assert_no_misses();
}

#[tokio::test]
async fn a_bbox_with_a_scale_denominator_and_a_width_is_a_bad_request() {
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            styles:
              rendering:
                enabled: true
                workers: 1
              sources:
                maplibre_demo: {maplibre_demo}
        ", maplibre_demo = fixture("styles/maplibre_demo.json").display()})
        .start()
        .await
        .expect("martin starts");

    let response = martin
        .get("/ogc/styles/maplibre_demo/map?bbox=-10,35,30,60&scale-denominator=5000000&width=800")
        .await;
    assert_eq!(response.status(), 400);
    insta::assert_snapshot!(response.text(), @"Parameters scale-denominator and width or height can't be used together");
    martin.stop().await;
}

#[tokio::test]
async fn a_bbox_in_an_unsupported_crs_is_a_bad_request() {
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            styles:
              rendering:
                enabled: true
                workers: 1
              sources:
                maplibre_demo: {maplibre_demo}
        ", maplibre_demo = fixture("styles/maplibre_demo.json").display()})
        .start()
        .await
        .expect("martin starts");

    let response = martin
        .get("/ogc/styles/maplibre_demo/map?bbox=2600000,1200000,2700000,1300000&bbox-crs=http://www.opengis.net/def/crs/EPSG/0/2056")
        .await;
    assert_eq!(response.status(), 400);
    insta::assert_snapshot!(response.text(), @"CRS http://www.opengis.net/def/crs/EPSG/0/2056 is not supported, only CRS84, EPSG:4326 and EPSG:3857 are");
    martin.stop().await;
}

#[tokio::test]
async fn an_unknown_style_has_no_map() {
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            styles:
              rendering:
                enabled: true
                workers: 1
              sources:
                maplibre_demo: {maplibre_demo}
        ", maplibre_demo = fixture("styles/maplibre_demo.json").display()})
        .start()
        .await
        .expect("martin starts");

    let response = martin.get("/ogc/styles/unknown/map").await;
    assert_eq!(response.status(), 404);
    martin.stop().await;
}

#[tokio::test]
async fn the_styles_link_their_maps() {
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            styles:
              rendering:
                enabled: true
                workers: 1
              sources:
                maplibre_demo: {maplibre_demo}
        ", maplibre_demo = fixture("styles/maplibre_demo.json").display()})
        .start()
        .await
        .expect("martin starts");

    let response = martin.get("/ogc/styles").await;
    assert_eq!(response.status(), 200);
    insta::assert_json_snapshot!(martin.redacted_json(&response), @r#"
    {
      "links": [
        {
          "href": "http://[ADDR]/ogc/styles",
          "rel": "self",
          "title": "This document",
          "type": "application/json"
        }
      ],
      "styles": [
        {
          "id": "maplibre_demo",
          "links": [
            {
              "href": "http://[ADDR]/ogc/styles/maplibre_demo",
              "rel": "stylesheet",
              "title": "MapLibre style",
              "type": "application/json"
            },
            {
              "href": "http://[ADDR]/ogc/styles/maplibre_demo/map",
              "rel": "https://www.opengis.net/def/rel/ogc/1.0/map",
              "title": "Map of the style",
              "type": "image/png"
            },
            {
              "href": "http://[ADDR]/ogc/styles/maplibre_demo/map",
              "rel": "http://www.opengis.net/def/rel/ogc/1.0/map",
              "title": "Map of the style",
              "type": "image/png"
            },
            {
              "href": "http://[ADDR]/ogc/styles/maplibre_demo/map/tiles",
              "rel": "http://www.opengis.net/def/rel/ogc/1.0/tilesets-map",
              "title": "Map tilesets of the style",
              "type": "application/json"
            }
          ],
          "title": "MapLibre"
        }
      ]
    }
    "#);
    martin.stop().await;
}

#[tokio::test]
async fn the_api_definition_describes_the_style_map_when_rendering() {
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            styles:
              rendering:
                enabled: true
                workers: 1
              sources:
                maplibre_demo: {maplibre_demo}
        ", maplibre_demo = fixture("styles/maplibre_demo.json").display()})
        .start()
        .await
        .expect("martin starts");

    let response = martin.get("/ogc/api").await;
    assert_eq!(response.status(), 200);
    let definition = response.json();
    insta::assert_json_snapshot!(definition["paths"]["/styles/{style_id}/map"]["get"]["operationId"], @r#""ogc.dataset.style.getMap""#);
    martin.stop().await;
}

#[tokio::test]
async fn the_conformance_declares_maps_when_rendering() {
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            styles:
              rendering:
                enabled: true
                workers: 1
              sources:
                maplibre_demo: {maplibre_demo}
        ", maplibre_demo = fixture("styles/maplibre_demo.json").display()})
        .start()
        .await
        .expect("martin starts");

    let response = martin.get("/ogc/conformance").await;
    assert_eq!(response.status(), 200);
    insta::assert_json_snapshot!(martin.redacted_json(&response), @r#"
    {
      "conformsTo": [
        "http://www.opengis.net/spec/ogcapi-common-1/1.0/conf/core",
        "http://www.opengis.net/spec/ogcapi-common-1/1.0/conf/landing-page",
        "http://www.opengis.net/spec/ogcapi-common-1/1.0/conf/json",
        "http://www.opengis.net/spec/ogcapi-tiles-1/1.0/conf/core",
        "http://www.opengis.net/spec/ogcapi-tiles-1/1.0/conf/tileset",
        "http://www.opengis.net/spec/ogcapi-tiles-1/1.0/conf/tilesets-list",
        "http://www.opengis.net/spec/ogcapi-tiles-1/1.0/conf/geodata-tilesets",
        "http://www.opengis.net/spec/ogcapi-tiles-1/1.0/conf/mvt",
        "http://www.opengis.net/spec/tms/2.0/conf/tilematrixset",
        "http://www.opengis.net/spec/tms/2.0/conf/json-tilematrixset",
        "http://www.opengis.net/spec/ogcapi-styles-1/1.0/conf/core",
        "http://www.opengis.net/spec/ogcapi-styles-1/1.0/conf/global-styles",
        "https://www.opengis.net/spec/ogcapi-maps-1/1.0/conf/core",
        "https://www.opengis.net/spec/ogcapi-maps-1/1.0/conf/dataset-map",
        "https://www.opengis.net/spec/ogcapi-maps-1/1.0/conf/collection-map",
        "https://www.opengis.net/spec/ogcapi-maps-1/1.0/conf/collections-selection",
        "https://www.opengis.net/spec/ogcapi-maps-1/1.0/conf/styled-map",
        "https://www.opengis.net/spec/ogcapi-maps-1/1.0/conf/png",
        "https://www.opengis.net/spec/ogcapi-maps-1/1.0/conf/jpeg",
        "https://www.opengis.net/spec/ogcapi-maps-1/1.0/conf/tiff",
        "https://www.opengis.net/spec/ogcapi-maps-1/1.0/conf/tilesets"
      ]
    }
    "#);
    martin.stop().await;
}

#[tokio::test]
async fn a_vector_collection_has_no_map() {
    let dir = temp_dir();
    let world_cities = mbtiles_fixture(dir.path(), "world_cities").await;
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            mbtiles:
              sources:
                world_cities: {world_cities}
            styles:
              rendering:
                enabled: true
                workers: 1
        ", world_cities = world_cities.display()})
        .start()
        .await
        .expect("martin starts");

    let response = martin.get("/ogc/collections/world_cities/map").await;
    assert_eq!(response.status(), 404);
    insta::assert_snapshot!(response.text(), @"Collection world_cities has no map");
    martin.stop().await;
}

#[tokio::test]
async fn a_raster_collection_map_draws_its_tiles() {
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            pmtiles:
              sources:
                toner: {toner}
            styles:
              rendering:
                enabled: true
                workers: 1
        ", toner = fixture("pmtiles/stamen_toner__raster_CC-BY+ODbL_z3.pmtiles").display()})
        .start()
        .await
        .expect("martin starts");

    let response = martin.get("/ogc/collections/toner/map?width=512").await;
    assert_eq!(response.status(), 200, "{}", response.text());
    insta::assert_snapshot!(map_description(&response), @"
    Png (512, 510)
    Content-Type: image/png
    Content-Crs: http://www.opengis.net/def/crs/EPSG/0/3857
    Content-Bbox: -20037508.34278925,-19959236.82582523,20037508.34278925,19959236.82582523
    ");
    assert_image_matches(fixture("ogc_maps/toner.png"), response.body());
    martin.stop().await;
}

#[tokio::test]
async fn a_raster_collection_on_another_grid_has_no_map() {
    let dir = temp_dir();
    let geography = mbtiles_fixture(dir.path(), "geography-class-png").await;
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            mbtiles:
              sources:
                geography:
                  path: {geography}
                  tile_grid: WorldCRS84Quad
            styles:
              rendering:
                enabled: true
                workers: 1
        ", geography = geography.display()})
        .start()
        .await
        .expect("martin starts");

    let response = martin.get("/ogc/collections/geography/map").await;
    assert_eq!(response.status(), 404);
    insta::assert_snapshot!(response.text(), @"Collection geography has no map");
    martin.stop().await;
}

#[tokio::test]
async fn a_raster_collection_gives_its_storage_crs_and_links_its_map() {
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            pmtiles:
              sources:
                toner: {toner}
            styles:
              rendering:
                enabled: true
                workers: 1
        ", toner = fixture("pmtiles/stamen_toner__raster_CC-BY+ODbL_z3.pmtiles").display()})
        .start()
        .await
        .expect("martin starts");

    let response = martin.get("/ogc/collections/toner").await;
    assert_eq!(response.status(), 200);
    insta::assert_json_snapshot!(martin.redacted_json(&response), @r#"
    {
      "crs": [
        "http://www.opengis.net/def/crs/EPSG/0/3857"
      ],
      "extent": {
        "spatial": {
          "bbox": [
            [
              -180.0,
              -85.0,
              180.0,
              85.0
            ]
          ],
          "crs": "http://www.opengis.net/def/crs/OGC/1.3/CRS84",
          "storageCrsBbox": [
            [
              -20037508.34278925,
              -19971868.88040858,
              20037508.34278925,
              19971868.88040858
            ]
          ]
        }
      },
      "id": "toner",
      "links": [
        {
          "href": "http://[ADDR]/ogc/collections/toner",
          "rel": "self",
          "title": "This collection",
          "type": "application/json"
        },
        {
          "href": "http://[ADDR]/ogc/collections/toner/tiles",
          "rel": "http://www.opengis.net/def/rel/ogc/1.0/tilesets-map",
          "title": "Tilesets",
          "type": "application/json"
        },
        {
          "href": "http://[ADDR]/ogc/collections/toner/map",
          "rel": "https://www.opengis.net/def/rel/ogc/1.0/map",
          "title": "Map of the collection",
          "type": "image/png"
        },
        {
          "href": "http://[ADDR]/ogc/collections/toner/map",
          "rel": "http://www.opengis.net/def/rel/ogc/1.0/map",
          "title": "Map of the collection",
          "type": "image/png"
        }
      ],
      "storageCrs": "http://www.opengis.net/def/crs/EPSG/0/3857",
      "title": "toner"
    }
    "#);
    martin.stop().await;
}

#[tokio::test]
async fn a_dataset_map_draws_every_raster_collection() {
    let dir = temp_dir();
    let world_cities = mbtiles_fixture(dir.path(), "world_cities").await;
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            mbtiles:
              sources:
                world_cities: {world_cities}
            pmtiles:
              sources:
                toner: {toner}
            styles:
              rendering:
                enabled: true
                workers: 1
        ",
            world_cities = world_cities.display(),
            toner = fixture("pmtiles/stamen_toner__raster_CC-BY+ODbL_z3.pmtiles").display(),
        })
        .start()
        .await
        .expect("martin starts");

    let response = martin.get("/ogc/map?width=512").await;
    assert_eq!(response.status(), 200, "{}", response.text());
    insta::assert_snapshot!(map_description(&response), @"
    Png (512, 510)
    Content-Type: image/png
    Content-Crs: http://www.opengis.net/def/crs/EPSG/0/3857
    Content-Bbox: -20037508.34278925,-19959236.82582523,20037508.34278925,19959236.82582523
    ");
    assert_image_matches(fixture("ogc_maps/toner.png"), response.body());
    martin.stop().await;
}

fn random_points_tile(fastpfor: bool) -> Vec<u8> {
    let mut layer = TileLayer::builder("points", 4096).expect("valid layer");
    let n = layer.add_property("n", PropKind::U32).expect("valid property");
    let mut seed: u32 = 1;
    let mut next_seeded_random = move || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        seed
    };
    for _ in 0..4000 {
        let x = i32::try_from(next_seeded_random() % 4096).expect("below 4096");
        let y = i32::try_from(next_seeded_random() % 4096).expect("below 4096");
        let mut feature = layer.feature(Geometry::Point(Point::new(x, y)));
        feature
            .property(n, PropValue::U32(Some(next_seeded_random() >> 12)))
            .expect("a u32 value");
        feature.finish().expect("valid feature");
    }
    let config = EncoderConfig::from_profile(Profile::Native(Network::default())).with_fastpfor(fastpfor);
    layer.finish().encode(config).expect("the layer encodes")
}

#[tokio::test]
async fn mlt_tiles_compressed_with_fastpfor_are_drawn() {
    let tile = random_points_tile(true);
    assert_ne!(
        tile.len(),
        random_points_tile(false).len(),
        "the encoder must pick FastPFOR for this tile, or the test checks nothing"
    );
    let dir = temp_dir();
    let hex = tile.iter().fold(String::new(), |mut hex, byte| {
        write!(hex, "{byte:02X}").expect("writing to a String cannot fail");
        hex
    });
    let sql = dir.path().join("points.sql");
    std::fs::write(
        &sql,
        formatdoc! {"
            CREATE TABLE metadata (name text, value text);
            INSERT INTO metadata VALUES('format', 'mlt');
            INSERT INTO metadata VALUES('minzoom', '0');
            INSERT INTO metadata VALUES('maxzoom', '0');
            INSERT INTO metadata VALUES('json', '{{\"vector_layers\":[{{\"id\":\"points\",\"fields\":{{\"n\":\"Number\"}}}}]}}');
            CREATE TABLE tiles (zoom_level integer, tile_column integer, tile_row integer, tile_data blob);
            CREATE UNIQUE INDEX tile_index ON tiles (zoom_level, tile_column, tile_row);
            INSERT INTO tiles VALUES(0, 0, 0, x'{hex}');
        "},
    )
    .expect("failed to write the tiles");
    let points = dir.path().join("points.mbtiles");
    mbtiles_from_sql(&sql, &points).await;

    let style = dir.path().join("points.json");
    let empty_style_until_martin_has_a_port = r#"{"version": 8, "sources": {}, "layers": []}"#;
    std::fs::write(&style, empty_style_until_martin_has_a_port).expect("failed to write the style");
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            mbtiles:
              sources:
                points: {points}
            styles:
              rendering:
                enabled: true
                workers: 1
              sources:
                points: {style}
        ", points = points.display(), style = style.display()})
        .start()
        .await
        .expect("failed to start martin");
    let red_points_from_martins_port = serde_json::json!({
        "version": 8,
        "sources": {
            "points": {"type": "vector", "url": format!("http://{}/points", martin.addr()), "encoding": "mlt"}
        },
        "layers": [
            {"id": "background", "type": "background", "paint": {"background-color": "#ffffff"}},
            {
                "id": "points",
                "type": "circle",
                "source": "points",
                "source-layer": "points",
                "paint": {"circle-color": "#ff0000", "circle-radius": 3}
            }
        ]
    });
    std::fs::write(&style, red_points_from_martins_port.to_string()).expect("failed to write the style");

    let map = martin.get("/ogc/styles/points/map?width=512&height=512").await;
    assert_eq!(map.status(), 200, "{}", map.text());
    let map = image::load_from_memory(map.body())
        .expect("the map is an image")
        .to_rgba8();
    let red = map
        .pixels()
        .filter(|pixel| pixel[0] > 200 && pixel[1] < 80 && pixel[2] < 80)
        .count();
    assert!(red > 0, "no point was drawn");

    martin.stop().await;
}

#[tokio::test]
async fn a_dataset_map_draws_only_the_collections_asked_for() {
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            pmtiles:
              sources:
                png: {png}
                toner: {toner}
            styles:
              rendering:
                enabled: true
                workers: 1
        ",
            png = fixture("pmtiles/png.pmtiles").display(),
            toner = fixture("pmtiles/stamen_toner__raster_CC-BY+ODbL_z3.pmtiles").display(),
        })
        .start()
        .await
        .expect("martin starts");

    let response = martin.get("/ogc/map?collections=toner&width=512").await;
    assert_eq!(response.status(), 200, "{}", response.text());
    insta::assert_snapshot!(map_description(&response), @"
    Png (512, 510)
    Content-Type: image/png
    Content-Crs: http://www.opengis.net/def/crs/EPSG/0/3857
    Content-Bbox: -20037508.34278925,-19959236.82582523,20037508.34278925,19959236.82582523
    ");
    assert_image_matches(fixture("ogc_maps/toner.png"), response.body());
    martin.stop().await;
}

#[tokio::test]
async fn a_dataset_map_draws_a_later_collection_over_an_earlier_one() {
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            cog:
              sources:
                naip: {naip}
            pmtiles:
              sources:
                toner: {toner}
            styles:
              rendering:
                enabled: true
                workers: 1
        ",
            naip = fixture("cog/usda_naip_512_deflate_z2.tif").display(),
            toner = fixture("pmtiles/stamen_toner__raster_CC-BY+ODbL_z3.pmtiles").display(),
        })
        .start()
        .await
        .expect("martin starts");

    let response = martin
        .get("/ogc/map?collections=toner,naip&bbox=-121.3505,41.9630,-121.3429,41.9723&width=512")
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    insta::assert_snapshot!(map_description(&response), @"
    Png (512, 843)
    Content-Type: image/png
    Content-Crs: http://www.opengis.net/def/crs/EPSG/0/3857
    Content-Bbox: -13508675.867509153,5155438.341398502,-13507829.83937912,5156831.313495407
    ");
    assert_image_matches(fixture("ogc_maps/naip_over_toner.png"), response.body());
    martin.stop().await;
}

#[tokio::test]
async fn a_dataset_map_draws_an_earlier_collection_under_a_later_one() {
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            cog:
              sources:
                naip: {naip}
            pmtiles:
              sources:
                toner: {toner}
            styles:
              rendering:
                enabled: true
                workers: 1
        ",
            naip = fixture("cog/usda_naip_512_deflate_z2.tif").display(),
            toner = fixture("pmtiles/stamen_toner__raster_CC-BY+ODbL_z3.pmtiles").display(),
        })
        .start()
        .await
        .expect("martin starts");

    let response = martin
        .get("/ogc/map?collections=naip,toner&bbox=-121.3505,41.9630,-121.3429,41.9723&width=512")
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    insta::assert_snapshot!(map_description(&response), @"
    Png (512, 843)
    Content-Type: image/png
    Content-Crs: http://www.opengis.net/def/crs/EPSG/0/3857
    Content-Bbox: -13508675.867509153,5155438.341398502,-13507829.83937912,5156831.313495407
    ");
    assert_image_matches(fixture("ogc_maps/toner_over_naip.png"), response.body());
    martin.stop().await;
}

#[tokio::test]
async fn a_dataset_map_of_more_collections_than_a_composite_tile_is_a_bad_request() {
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            pmtiles:
              sources:
                toner: {toner}
            styles:
              rendering:
                enabled: true
                workers: 1
        ",
            toner = fixture("pmtiles/stamen_toner__raster_CC-BY+ODbL_z3.pmtiles").display(),
        })
        .start()
        .await
        .expect("martin starts");

    let collections = vec!["toner"; 129].join(",");
    let response = martin.get(&format!("/ogc/map?collections={collections}")).await;
    assert_eq!(response.status(), 400);
    insta::assert_snapshot!(response.text(), @"Requested 129 source ids, but at most 128 are allowed per request");
    martin.stop().await;
}

#[tokio::test]
async fn a_dataset_map_takes_collections_by_url() {
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            pmtiles:
              sources:
                png: {png}
                toner: {toner}
            styles:
              rendering:
                enabled: true
                workers: 1
        ",
            png = fixture("pmtiles/png.pmtiles").display(),
            toner = fixture("pmtiles/stamen_toner__raster_CC-BY+ODbL_z3.pmtiles").display(),
        })
        .start()
        .await
        .expect("martin starts");

    let url = format!("http://{}/ogc/collections/toner", martin.addr());
    let response = martin.get(&format!("/ogc/map?collections={url}&width=512")).await;
    assert_eq!(response.status(), 200, "{}", response.text());
    insta::assert_snapshot!(map_description(&response), @"
    Png (512, 510)
    Content-Type: image/png
    Content-Crs: http://www.opengis.net/def/crs/EPSG/0/3857
    Content-Bbox: -20037508.34278925,-19959236.82582523,20037508.34278925,19959236.82582523
    ");
    assert_image_matches(fixture("ogc_maps/toner.png"), response.body());
    martin.stop().await;
}

#[tokio::test]
async fn a_dataset_map_of_a_collection_without_a_map_is_a_bad_request() {
    let dir = temp_dir();
    let world_cities = mbtiles_fixture(dir.path(), "world_cities").await;
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            mbtiles:
              sources:
                world_cities: {world_cities}
            styles:
              rendering:
                enabled: true
                workers: 1
        ", world_cities = world_cities.display()})
        .start()
        .await
        .expect("martin starts");

    let response = martin.get("/ogc/map?collections=world_cities").await;
    assert_eq!(response.status(), 400);
    insta::assert_snapshot!(response.text(), @"Collection world_cities does not exist or has no map");
    martin.stop().await;
}

#[tokio::test]
async fn the_landing_page_links_the_dataset_map_and_gives_its_extent() {
    let dir = temp_dir();
    let world_cities = mbtiles_fixture(dir.path(), "world_cities").await;
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            mbtiles:
              sources:
                world_cities: {world_cities}
            styles:
              rendering:
                enabled: true
                workers: 1
        ", world_cities = world_cities.display()})
        .start()
        .await
        .expect("martin starts");

    let response = martin.get("/ogc").await;
    assert_eq!(response.status(), 200);
    insta::assert_json_snapshot!(martin.redacted_json(&response));
    martin.stop().await;
}

#[tokio::test]
async fn a_style_map_tile_is_256_pixels() {
    let cassette = Cassette::serving(&["demotiles.maplibre.org"]).await;
    let maplibre_demo = cassette.style(fixture("styles/maplibre_demo.json"));
    let maplibre_demo = maplibre_demo.display();
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            styles:
              rendering:
                enabled: true
                workers: 1
              sources:
                maplibre_demo: {maplibre_demo}
        "})
        .start()
        .await
        .expect("martin starts");

    let response = martin
        .get("/ogc/styles/maplibre_demo/map/tiles/WebMercatorQuad/2/1/2")
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    insta::assert_snapshot!(map_description(&response), @"
    Png (256, 256)
    Content-Type: image/png
    Content-Crs: -
    Content-Bbox: -
    ");
    assert_image_matches(fixture("ogc_maps/maplibre_demo_tile_2_1_2.png"), response.body());
    martin.stop().await;
    cassette.assert_no_misses();
}

#[tokio::test]
async fn the_dataset_map_tileset_templates_its_tiles() {
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            pmtiles:
              sources:
                toner: {toner}
            styles:
              rendering:
                enabled: true
                workers: 1
        ", toner = fixture("pmtiles/stamen_toner__raster_CC-BY+ODbL_z3.pmtiles").display()})
        .start()
        .await
        .expect("martin starts");

    let response = martin.get("/ogc/map/tiles/WebMercatorQuad").await;
    assert_eq!(response.status(), 200);
    insta::assert_json_snapshot!(martin.redacted_json(&response));
    martin.stop().await;
}

#[tokio::test]
async fn a_dataset_map_tile_draws_the_collections_in_id_order() {
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            cog:
              sources:
                naip: {naip}
            pmtiles:
              sources:
                basemap: {toner}
            styles:
              rendering:
                enabled: true
                workers: 1
        ",
            naip = fixture("cog/usda_naip_512_deflate_z2.tif").display(),
            toner = fixture("pmtiles/stamen_toner__raster_CC-BY+ODbL_z3.pmtiles").display(),
        })
        .start()
        .await
        .expect("martin starts");

    let response = martin.get("/ogc/map/tiles/WebMercatorQuad/17/48670/21354").await;
    assert_eq!(response.status(), 200, "{}", response.text());
    insta::assert_snapshot!(map_description(&response), @"
    Png (256, 256)
    Content-Type: image/png
    Content-Crs: -
    Content-Bbox: -
    ");
    assert_image_matches(fixture("ogc_maps/dataset_tile_naip_over_basemap.png"), response.body());
    martin.stop().await;
}

#[tokio::test]
async fn a_dataset_map_tile_draws_a_collection_later_in_id_order_on_top() {
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            cog:
              sources:
                naip: {naip}
            pmtiles:
              sources:
                toner: {toner}
            styles:
              rendering:
                enabled: true
                workers: 1
        ",
            naip = fixture("cog/usda_naip_512_deflate_z2.tif").display(),
            toner = fixture("pmtiles/stamen_toner__raster_CC-BY+ODbL_z3.pmtiles").display(),
        })
        .start()
        .await
        .expect("martin starts");

    let response = martin.get("/ogc/map/tiles/WebMercatorQuad/17/48670/21354").await;
    assert_eq!(response.status(), 200, "{}", response.text());
    insta::assert_snapshot!(map_description(&response), @"
    Png (256, 256)
    Content-Type: image/png
    Content-Crs: -
    Content-Bbox: -
    ");
    assert_image_matches(fixture("ogc_maps/dataset_tile_toner_over_naip.png"), response.body());
    martin.stop().await;
}

#[tokio::test]
async fn map_tiles_are_only_on_web_mercator_quad() {
    let dir = temp_dir();
    let world_cities = mbtiles_fixture(dir.path(), "world_cities").await;
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            mbtiles:
              sources:
                world_cities: {world_cities}
            styles:
              rendering:
                enabled: true
                workers: 1
        ", world_cities = world_cities.display()})
        .start()
        .await
        .expect("martin starts");

    let response = martin.get("/ogc/map/tiles/WorldCRS84Quad/0/0/0").await;
    assert_eq!(response.status(), 404);
    insta::assert_snapshot!(response.text(), @"Maps are only tiled on WebMercatorQuad, not on WorldCRS84Quad");
    martin.stop().await;
}

#[tokio::test]
async fn a_map_tile_outside_the_grid_is_not_found() {
    let dir = temp_dir();
    let world_cities = mbtiles_fixture(dir.path(), "world_cities").await;
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            mbtiles:
              sources:
                world_cities: {world_cities}
            styles:
              rendering:
                enabled: true
                workers: 1
        ", world_cities = world_cities.display()})
        .start()
        .await
        .expect("martin starts");

    let response = martin.get("/ogc/map/tiles/WebMercatorQuad/1/2/0").await;
    assert_eq!(response.status(), 404);
    insta::assert_snapshot!(response.text(), @"Map tile 1/2/0 is outside WebMercatorQuad");
    martin.stop().await;
}

#[tokio::test]
async fn the_dataset_map_tilesets_are_forbidden_without_rendering() {
    let dir = temp_dir();
    let world_cities = mbtiles_fixture(dir.path(), "world_cities").await;
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            mbtiles:
              sources:
                world_cities: {world_cities}
            styles:
              rendering: false
        ", world_cities = world_cities.display()})
        .start()
        .await
        .expect("martin starts");

    let list = martin.get("/ogc/map/tiles").await;
    assert_eq!(list.status(), 403);
    insta::assert_snapshot!(list.text(), @"Rendering is disabled");
    let tileset = martin.get("/ogc/map/tiles/WebMercatorQuad").await;
    assert_eq!(tileset.status(), 403);
    insta::assert_snapshot!(tileset.text(), @"Rendering is disabled");
    martin.stop().await;
}

#[tokio::test]
async fn the_style_map_tilesets_are_forbidden_without_rendering() {
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            styles:
              rendering: false
              sources:
                maplibre_demo: {maplibre_demo}
        ", maplibre_demo = fixture("styles/maplibre_demo.json").display()})
        .start()
        .await
        .expect("martin starts");

    let list = martin.get("/ogc/styles/maplibre_demo/map/tiles").await;
    assert_eq!(list.status(), 403);
    insta::assert_snapshot!(list.text(), @"Rendering is disabled");
    let tileset = martin.get("/ogc/styles/maplibre_demo/map/tiles/WebMercatorQuad").await;
    assert_eq!(tileset.status(), 403);
    insta::assert_snapshot!(tileset.text(), @"Rendering is disabled");
    martin.stop().await;
}

#[rstest]
#[tokio::test]
async fn a_relative_source_asking_for_mlt_is_drawn_from_the_stored_mvt_tiles(
    #[values("disabled", "auto")] convert_to_mlt: &str,
    #[values(
        "/style/cities/0/0/0.png",
        "/style/cities/static/0,0,0/256x256.png",
        "/ogc/styles/cities/map/tiles/WebMercatorQuad/0/0/0",
        "/ogc/styles/cities/map?width=512&height=512"
    )]
    path: &str,
) {
    let dir = temp_dir();
    let cities = mbtiles_fixture(dir.path(), "world_cities").await;
    let cities = cities.display();
    let style = dir.path().join("cities.json");
    let red_cities = serde_json::json!({
        "version": 8,
        "sources": {"cities": {"type": "vector", "url": "/cities", "encoding": "mlt"}},
        "layers": [
            {"id": "background", "type": "background", "paint": {"background-color": "#ffffff"}},
            {
                "id": "cities",
                "type": "circle",
                "source": "cities",
                "source-layer": "cities",
                "paint": {"circle-color": "#ff0000", "circle-radius": 6}
            }
        ]
    });
    std::fs::write(&style, red_cities.to_string()).expect("failed to write the style");
    let style = style.display();
    let mut martin = Martin::builder()
        .config(&formatdoc! {"
            convert_to_mlt: {convert_to_mlt}
            mbtiles:
              sources:
                cities: {cities}
            styles:
              rendering:
                enabled: true
              sources:
                cities: {style}
        "})
        .start()
        .await
        .expect("failed to start martin");

    let map = martin.get(path).await;
    assert_eq!(map.status(), 200, "{}", map.text());
    let map = image::load_from_memory(map.body())
        .expect("the map is an image")
        .to_rgba8();
    let red = map
        .pixels()
        .filter(|pixel| pixel[0] > 200 && pixel[1] < 80 && pixel[2] < 80)
        .count();
    assert!(red > 0, "no city was drawn");

    martin.stop().await;
}
