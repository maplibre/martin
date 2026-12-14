use cog_tiles::{KeyTemplate, MAX_ZOOM, MosaicTemplateError, TileCoord};
use rstest::rstest;

const MAX_COORD: u32 = (1 << MAX_ZOOM) - 1;

#[test]
fn invalid_templates_return_expected_error() {
    let cases = [
        ("", MosaicTemplateError::MissingCoordinates),
        ("plain.tif", MosaicTemplateError::MissingCoordinates),
        ("{z}/{x}.tif", MosaicTemplateError::MissingCoordinates),
        ("{z}/{y}.tif", MosaicTemplateError::MissingCoordinates),
        ("{z}/{-y}.tif", MosaicTemplateError::MissingCoordinates),
        ("{q}.tif", MosaicTemplateError::UnknownPlaceholder("q".to_owned())),
        ("{}.tif", MosaicTemplateError::UnknownPlaceholder(String::new())),
        ("{quadkey.tif", MosaicTemplateError::UnmatchedOpen),
        ("{x}/{y", MosaicTemplateError::UnmatchedOpen),
        ("a}{quadkey}.tif", MosaicTemplateError::UnmatchedClose),
        ("}.tif", MosaicTemplateError::UnmatchedClose),
        ("../{quadkey}.tif", MosaicTemplateError::NotRelative),
        ("dir/{quadkey}/../tile.tif", MosaicTemplateError::NotRelative),
        ("/abs/{quadkey}.tif", MosaicTemplateError::NotRelative),
    ];

    for (input, expected) in cases {
        assert_eq!(
            KeyTemplate::new(input).unwrap_err(),
            expected,
            "template {input:?} should fail with {expected:?}"
        );
    }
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
    let cases = [
        (0, 0, 0, ""),
        (1, 0, 0, "0"),
        (1, 1, 0, "1"),
        (1, 0, 1, "2"),
        (1, 1, 1, "3"),
        (3, 2, 5, "212"),
        (15, 16_374, 10_897, "031313131130112"),
    ];

    for (z, x, y, expected_qk) in cases {
        let tile = TileCoord::new(z, x, y).unwrap();
        let expected = format!("ortho/{expected_qk}.tif");
        assert_eq!(template.render(tile), expected, "render {z}/{x}/{y}");
        assert_eq!(template.parse(&expected, z), Some(tile), "parse {expected:?} at z={z}");
    }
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
    let cases = [
        (0, 0, 0, "0/0/0.tif"),
        (1, 1, 0, "1/1/1.tif"),
        (1, 1, 1, "1/1/0.tif"),
        (3, 2, 5, "3/2/2.tif"),
        (3, 2, 2, "3/2/5.tif"),
    ];

    for (z, x, y, expected) in cases {
        let tile = TileCoord::new(z, x, y).unwrap();
        assert_eq!(template.render(tile), expected, "render {z}/{x}/{y}");
        assert_eq!(template.parse(expected, z), Some(tile), "parse {expected:?} at z={z}");
    }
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
    let cases = [
        (
            "zoom above max",
            "{quadkey}.tif",
            "0000000000000000000000000000000.tif",
            MAX_ZOOM + 1,
        ),
        ("quadkey too short", "{quadkey}.tif", "21.tif", 3),
        ("quadkey too long", "{quadkey}.tif", "2120.tif", 3),
        ("quadkey non-base4", "{quadkey}.tif", "214.tif", 3),
        ("zero-padded x", "{z}/{x}/{y}.tif", "3/02/5.tif", 3),
        ("zero-padded z", "{z}/{x}/{y}.tif", "03/2/5.tif", 3),
        ("wrong zoom", "{z}/{x}/{y}.tif", "4/2/5.tif", 3),
        ("x out of range", "{z}/{x}/{y}.tif", "2/4/0.tif", 2),
        ("y out of range", "{z}/{x}/{y}.tif", "2/0/4.tif", 2),
        ("flipped y out of range", "{z}/{x}/{-y}.tif", "2/0/4.tif", 2),
        ("x integer overflow", "{x}_{y}.tif", "99999999999999999999_0.tif", 2),
        ("missing prefix", "dir/{quadkey}.tif", "212.tif", 3),
        ("trailing suffix", "{quadkey}.tif", "212.tif.aux", 3),
        ("empty coord", "{x}_{y}.tif", "_0.tif", 2),
    ];

    for (label, pattern, key, z) in cases {
        let template = KeyTemplate::new(pattern).unwrap();
        assert_eq!(
            template.parse(key, z),
            None,
            "{label}: expected {key:?} (z={z}) to be rejected by {pattern:?}"
        );
    }
}
