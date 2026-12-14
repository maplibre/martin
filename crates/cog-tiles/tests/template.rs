use cog_tiles::{KeyTemplate, MAX_ZOOM, MosaicTemplateError, TileCoord};
use rstest::rstest;

const MAX_COORD: u32 = (1 << MAX_ZOOM) - 1;

#[test]
fn invalid_templates_return_expected_error() {
    assert_eq!(
        KeyTemplate::new("").unwrap_err(),
        MosaicTemplateError::MissingCoordinates
    );
    assert_eq!(
        KeyTemplate::new("plain.tif").unwrap_err(),
        MosaicTemplateError::MissingCoordinates
    );
    assert_eq!(
        KeyTemplate::new("{z}/{x}.tif").unwrap_err(),
        MosaicTemplateError::MissingCoordinates
    );
    assert_eq!(
        KeyTemplate::new("{z}/{y}.tif").unwrap_err(),
        MosaicTemplateError::MissingCoordinates
    );
    assert_eq!(
        KeyTemplate::new("{z}/{-y}.tif").unwrap_err(),
        MosaicTemplateError::MissingCoordinates
    );
    assert_eq!(
        KeyTemplate::new("{q}.tif").unwrap_err(),
        MosaicTemplateError::UnknownPlaceholder("q".to_owned())
    );
    assert_eq!(
        KeyTemplate::new("{}.tif").unwrap_err(),
        MosaicTemplateError::UnknownPlaceholder(String::new())
    );
    assert_eq!(
        KeyTemplate::new("{quadkey.tif").unwrap_err(),
        MosaicTemplateError::UnmatchedOpen
    );
    assert_eq!(
        KeyTemplate::new("{x}/{y").unwrap_err(),
        MosaicTemplateError::UnmatchedOpen
    );
    assert_eq!(
        KeyTemplate::new("a}{quadkey}.tif").unwrap_err(),
        MosaicTemplateError::UnmatchedClose
    );
    assert_eq!(
        KeyTemplate::new("}.tif").unwrap_err(),
        MosaicTemplateError::UnmatchedClose
    );
    assert_eq!(
        KeyTemplate::new("../{quadkey}.tif").unwrap_err(),
        MosaicTemplateError::NotRelative
    );
    assert_eq!(
        KeyTemplate::new("dir/{quadkey}/../tile.tif").unwrap_err(),
        MosaicTemplateError::NotRelative
    );
    assert_eq!(
        KeyTemplate::new("/abs/{quadkey}.tif").unwrap_err(),
        MosaicTemplateError::NotRelative
    );
}

#[test]
fn curdir_prefix_is_accepted_and_original_string_is_preserved() {
    let template = KeyTemplate::new("./tiles/{quadkey}.tif").unwrap();
    assert_eq!(template.as_str(), "./tiles/{quadkey}.tif");

    let tile = TileCoord::new(2, 1, 3).unwrap();
    let rendered = template.render(tile);
    assert_eq!(rendered, "./tiles/23.tif");
    assert_eq!(template.parse(&rendered, 2), Some(tile));
}

#[test]
fn quadkey_render_and_parse_round_trip() {
    let template = KeyTemplate::new("ortho/{quadkey}.tif").unwrap();

    assert_eq!(template.render(TileCoord::new(0, 0, 0).unwrap()), "ortho/.tif");
    assert_eq!(template.parse("ortho/.tif", 0), Some(TileCoord::new(0, 0, 0).unwrap()));

    assert_eq!(template.render(TileCoord::new(1, 0, 0).unwrap()), "ortho/0.tif");
    assert_eq!(template.parse("ortho/0.tif", 1), Some(TileCoord::new(1, 0, 0).unwrap()));

    assert_eq!(template.render(TileCoord::new(1, 1, 0).unwrap()), "ortho/1.tif");
    assert_eq!(template.parse("ortho/1.tif", 1), Some(TileCoord::new(1, 1, 0).unwrap()));

    assert_eq!(template.render(TileCoord::new(1, 0, 1).unwrap()), "ortho/2.tif");
    assert_eq!(template.parse("ortho/2.tif", 1), Some(TileCoord::new(1, 0, 1).unwrap()));

    assert_eq!(template.render(TileCoord::new(1, 1, 1).unwrap()), "ortho/3.tif");
    assert_eq!(template.parse("ortho/3.tif", 1), Some(TileCoord::new(1, 1, 1).unwrap()));

    assert_eq!(template.render(TileCoord::new(3, 2, 5).unwrap()), "ortho/212.tif");
    assert_eq!(
        template.parse("ortho/212.tif", 3),
        Some(TileCoord::new(3, 2, 5).unwrap())
    );

    assert_eq!(
        template.render(TileCoord::new(15, 16_374, 10_897).unwrap()),
        "ortho/031313131130112.tif"
    );
    assert_eq!(
        template.parse("ortho/031313131130112.tif", 15),
        Some(TileCoord::new(15, 16_374, 10_897).unwrap())
    );
}

#[rstest]
fn max_zoom_boundaries_round_trip_across_all_placeholders(
    #[values(
        "{quadkey}.tif",
        "{z}/{x}/{y}.tif",
        "{z}/{x}/{-y}.tif",
        "{z}/{quadkey}/{x}_{y}_{-y}.tif"
    )]
    pattern: &str,
    #[values(0, MAX_COORD)] x: u32,
    #[values(0, MAX_COORD)] y: u32,
) {
    let template = KeyTemplate::new(pattern).unwrap();
    let tile = TileCoord::new(MAX_ZOOM, x, y).unwrap();
    let rendered = template.render(tile);
    assert_eq!(
        template.parse(&rendered, MAX_ZOOM),
        Some(tile),
        "round-trip failed for pattern {pattern:?} rendered as {rendered:?}"
    );
}

#[test]
fn max_zoom_quadkey_renders_all_zeros_and_all_threes_at_corners() {
    let qk = KeyTemplate::new("{quadkey}").unwrap();
    assert_eq!(
        qk.render(TileCoord::new(MAX_ZOOM, 0, 0).unwrap()),
        "0".repeat(usize::from(MAX_ZOOM))
    );
    assert_eq!(
        qk.render(TileCoord::new(MAX_ZOOM, MAX_COORD, MAX_COORD).unwrap()),
        "3".repeat(usize::from(MAX_ZOOM))
    );
}

#[test]
fn tms_flipped_y_round_trips() {
    let template = KeyTemplate::new("{z}/{x}/{-y}.tif").unwrap();

    assert_eq!(template.render(TileCoord::new(0, 0, 0).unwrap()), "0/0/0.tif");
    assert_eq!(template.parse("0/0/0.tif", 0), Some(TileCoord::new(0, 0, 0).unwrap()));

    assert_eq!(template.render(TileCoord::new(1, 1, 0).unwrap()), "1/1/1.tif");
    assert_eq!(template.parse("1/1/1.tif", 1), Some(TileCoord::new(1, 1, 0).unwrap()));

    assert_eq!(template.render(TileCoord::new(1, 1, 1).unwrap()), "1/1/0.tif");
    assert_eq!(template.parse("1/1/0.tif", 1), Some(TileCoord::new(1, 1, 1).unwrap()));

    assert_eq!(template.render(TileCoord::new(3, 2, 5).unwrap()), "3/2/2.tif");
    assert_eq!(template.parse("3/2/2.tif", 3), Some(TileCoord::new(3, 2, 5).unwrap()));

    assert_eq!(template.render(TileCoord::new(3, 2, 2).unwrap()), "3/2/5.tif");
    assert_eq!(template.parse("3/2/5.tif", 3), Some(TileCoord::new(3, 2, 2).unwrap()));
}

#[test]
fn repeated_placeholders_require_matching_values() {
    let repeated = KeyTemplate::new("{z}/{x}/{y}/{x}_{y}.tif").unwrap();
    let tile = TileCoord::new(3, 2, 5).unwrap();
    assert_eq!(repeated.parse("3/2/5/2_5.tif", 3), Some(tile));
    assert_eq!(repeated.parse("3/2/5/1_5.tif", 3), None);
}

#[test]
fn y_and_flipped_y_placeholders_must_agree() {
    let both_y = KeyTemplate::new("{z}/{x}/{y}_{-y}.tif").unwrap();
    let tile = TileCoord::new(3, 2, 5).unwrap();
    assert_eq!(both_y.parse("3/2/5_2.tif", 3), Some(tile));
    assert_eq!(both_y.parse("3/2/5_3.tif", 3), None);
}

#[test]
fn quadkey_and_xy_placeholders_must_agree() {
    let with_qk = KeyTemplate::new("{quadkey}_{x}_{y}.tif").unwrap();
    let tile = TileCoord::new(3, 2, 5).unwrap();
    assert_eq!(with_qk.parse("212_2_5.tif", 3), Some(tile));
    assert_eq!(with_qk.parse("212_3_5.tif", 3), None);
}

#[test]
fn parse_rejects_malformed_or_non_canonical_keys() {
    let qk = KeyTemplate::new("{quadkey}.tif").unwrap();
    assert_eq!(
        qk.parse("0000000000000000000000000000000.tif", MAX_ZOOM + 1),
        None,
        "zoom above max"
    );
    assert_eq!(qk.parse("21.tif", 3), None, "quadkey too short");
    assert_eq!(qk.parse("2120.tif", 3), None, "quadkey too long");
    assert_eq!(qk.parse("214.tif", 3), None, "quadkey non-base4");
    assert_eq!(qk.parse("212.tif.aux", 3), None, "trailing suffix");

    let zxy = KeyTemplate::new("{z}/{x}/{y}.tif").unwrap();
    assert_eq!(zxy.parse("3/02/5.tif", 3), None, "zero-padded x");
    assert_eq!(zxy.parse("03/2/5.tif", 3), None, "zero-padded z");
    assert_eq!(zxy.parse("4/2/5.tif", 3), None, "wrong zoom");
    assert_eq!(zxy.parse("2/4/0.tif", 2), None, "x out of range");
    assert_eq!(zxy.parse("2/0/4.tif", 2), None, "y out of range");

    let tms = KeyTemplate::new("{z}/{x}/{-y}.tif").unwrap();
    assert_eq!(tms.parse("2/0/4.tif", 2), None, "flipped y out of range");

    let xy = KeyTemplate::new("{x}_{y}.tif").unwrap();
    assert_eq!(xy.parse("99999999999999999999_0.tif", 2), None, "x integer overflow");
    assert_eq!(xy.parse("_0.tif", 2), None, "empty coord");

    let prefixed = KeyTemplate::new("dir/{quadkey}.tif").unwrap();
    assert_eq!(prefixed.parse("212.tif", 3), None, "missing prefix");
}
