use cog_tiles::{KeyTemplate, MAX_ZOOM, MosaicTemplateError, TileCoord};
use rstest::rstest;

#[rstest]
#[case("", MosaicTemplateError::MissingCoordinates)]
#[case("plain.tif", MosaicTemplateError::MissingCoordinates)]
#[case("{z}/{x}.tif", MosaicTemplateError::MissingCoordinates)]
#[case("{z}/{y}.tif", MosaicTemplateError::MissingCoordinates)]
#[case("{z}/{-y}.tif", MosaicTemplateError::MissingCoordinates)]
#[case("{q}.tif", MosaicTemplateError::UnknownPlaceholder("q".to_owned()))]
#[case("{}.tif", MosaicTemplateError::UnknownPlaceholder(String::new()))]
#[case("{quadkey.tif", MosaicTemplateError::UnmatchedOpen)]
#[case("{x}/{y", MosaicTemplateError::UnmatchedOpen)]
#[case("a}{quadkey}.tif", MosaicTemplateError::UnmatchedClose)]
#[case("}.tif", MosaicTemplateError::UnmatchedClose)]
#[case("../{quadkey}.tif", MosaicTemplateError::NotRelative)]
#[case("dir/{quadkey}/../tile.tif", MosaicTemplateError::NotRelative)]
#[case("/abs/{quadkey}.tif", MosaicTemplateError::NotRelative)]
fn invalid_templates_return_expected_error(#[case] input: &str, #[case] expected: MosaicTemplateError) {
    assert_eq!(KeyTemplate::new(input).unwrap_err(), expected);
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

#[rstest]
#[case(0, 0, 0, "")]
#[case(1, 0, 0, "0")]
#[case(1, 1, 0, "1")]
#[case(1, 0, 1, "2")]
#[case(1, 1, 1, "3")]
#[case(3, 2, 5, "212")]
#[case(15, 16_374, 10_897, "031313131130112")]
fn quadkey_render_and_parse_round_trip(#[case] z: u8, #[case] x: u32, #[case] y: u32, #[case] expected_qk: &str) {
    let template = KeyTemplate::new("ortho/{quadkey}.tif").unwrap();
    let tile = TileCoord::new(z, x, y).unwrap();
    let expected = format!("ortho/{expected_qk}.tif");

    assert_eq!(template.render(tile), expected);
    assert_eq!(template.parse(&expected, z), Some(tile));
}

#[test]
fn max_zoom_boundaries_round_trip_across_all_placeholders() {
    let max_coord = u32::try_from((1_u64 << MAX_ZOOM) - 1).unwrap();
    let corners = [
        TileCoord::new(MAX_ZOOM, 0, 0).unwrap(),
        TileCoord::new(MAX_ZOOM, max_coord, 0).unwrap(),
        TileCoord::new(MAX_ZOOM, 0, max_coord).unwrap(),
        TileCoord::new(MAX_ZOOM, max_coord, max_coord).unwrap(),
    ];

    let templates = [
        KeyTemplate::new("{quadkey}.tif").unwrap(),
        KeyTemplate::new("{z}/{x}/{y}.tif").unwrap(),
        KeyTemplate::new("{z}/{x}/{-y}.tif").unwrap(),
        KeyTemplate::new("{z}/{quadkey}/{x}_{y}_{-y}.tif").unwrap(),
    ];

    for template in &templates {
        for tile in corners {
            let rendered = template.render(tile);
            assert_eq!(template.parse(&rendered, MAX_ZOOM), Some(tile), "{rendered}");
        }
    }

    let qk = KeyTemplate::new("{quadkey}").unwrap();
    assert_eq!(qk.render(corners[0]), "0".repeat(usize::from(MAX_ZOOM)));
    assert_eq!(qk.render(corners[3]), "3".repeat(usize::from(MAX_ZOOM)));
}

#[rstest]
#[case(0, 0, 0, "0/0/0.tif")]
#[case(1, 1, 0, "1/1/1.tif")]
#[case(1, 1, 1, "1/1/0.tif")]
#[case(3, 2, 5, "3/2/2.tif")]
#[case(3, 2, 2, "3/2/5.tif")]
fn tms_flipped_y_round_trips(#[case] z: u8, #[case] x: u32, #[case] y: u32, #[case] expected: &str) {
    let template = KeyTemplate::new("{z}/{x}/{-y}.tif").unwrap();
    let tile = TileCoord::new(z, x, y).unwrap();

    assert_eq!(template.render(tile), expected);
    assert_eq!(template.parse(expected, z), Some(tile));
}

#[test]
fn repeated_and_combined_placeholders_require_consistency() {
    let repeated = KeyTemplate::new("{z}/{x}/{y}/{x}_{y}.tif").unwrap();
    let tile = TileCoord::new(3, 2, 5).unwrap();
    assert_eq!(repeated.parse("3/2/5/2_5.tif", 3), Some(tile));
    assert_eq!(repeated.parse("3/2/5/1_5.tif", 3), None);

    let both_y = KeyTemplate::new("{z}/{x}/{y}_{-y}.tif").unwrap();
    assert_eq!(both_y.parse("3/2/5_2.tif", 3), Some(tile));
    assert_eq!(both_y.parse("3/2/5_3.tif", 3), None);

    let with_qk = KeyTemplate::new("{quadkey}_{x}_{y}.tif").unwrap();
    assert_eq!(with_qk.parse("212_2_5.tif", 3), Some(tile));
    assert_eq!(with_qk.parse("212_3_5.tif", 3), None);
}

#[rstest]
#[case::zoom_above_max("{quadkey}.tif", "0000000000000000000000000000000.tif", MAX_ZOOM + 1)]
#[case::quadkey_too_short("{quadkey}.tif", "21.tif", 3)]
#[case::quadkey_too_long("{quadkey}.tif", "2120.tif", 3)]
#[case::quadkey_non_base4("{quadkey}.tif", "214.tif", 3)]
#[case::zero_padded_x("{z}/{x}/{y}.tif", "3/02/5.tif", 3)]
#[case::zero_padded_z("{z}/{x}/{y}.tif", "03/2/5.tif", 3)]
#[case::wrong_zoom("{z}/{x}/{y}.tif", "4/2/5.tif", 3)]
#[case::x_out_of_range("{z}/{x}/{y}.tif", "2/4/0.tif", 2)]
#[case::y_out_of_range("{z}/{x}/{y}.tif", "2/0/4.tif", 2)]
#[case::flipped_y_out_of_range("{z}/{x}/{-y}.tif", "2/0/4.tif", 2)]
#[case::x_integer_overflow("{x}_{y}.tif", "99999999999999999999_0.tif", 2)]
#[case::missing_prefix("dir/{quadkey}.tif", "212.tif", 3)]
#[case::trailing_suffix("{quadkey}.tif", "212.tif.aux", 3)]
#[case::empty_coord("{x}_{y}.tif", "_0.tif", 2)]
fn parse_rejects_malformed_or_non_canonical_keys(#[case] pattern: &str, #[case] key: &str, #[case] z: u8) {
    let template = KeyTemplate::new(pattern).unwrap();
    assert_eq!(template.parse(key, z), None);
}
