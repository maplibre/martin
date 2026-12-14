-- Multiple named layers used to test layer selection, SRS checks, envelope parsing,
-- quoted identifiers, GDAL /vsi* paths, error paths, and end-to-end UTM serving.

INSERT INTO gpkg_contents (table_name, data_type) VALUES
    ('beta', 'features'),
    ('alpha', 'features'),
    ('big_endian', 'features'),
    ('tile "layer"', 'features'),
    ('vsi_locations', 'features'),
    ('mercator', 'features'),
    ('empty_layer', 'features'),
    ('fp_bad_magic', 'features'),
    ('fp_empty', 'features'),
    ('fp_no_envelope', 'features'),
    ('fp_truncated', 'features'),
    ('bad_vsi', 'features'),
    ('signed_url', 'features'),
    ('utm', 'features');

INSERT INTO gpkg_geometry_columns (table_name, column_name, srs_id) VALUES
    ('beta', 'geom', 4326),
    ('alpha', 'geom', 4326),
    ('big_endian', 'geom', 4327),
    ('tile "layer"', 'the geom', 4326),
    ('vsi_locations', 'geom', 4326),
    ('mercator', 'geom', 3857),
    ('empty_layer', 'geom', 4326),
    ('fp_bad_magic', 'geom', 4326),
    ('fp_empty', 'geom', 4326),
    ('fp_no_envelope', 'geom', 4326),
    ('fp_truncated', 'geom', 4326),
    ('bad_vsi', 'geom', 4326),
    ('signed_url', 'geom', 4326),
    ('utm', 'geom', 4326);

-- [0.0, 0.0, 1.0, 1.0] (LE): 47500003E6100000 0000000000000000 000000000000F03F 0000000000000000 000000000000F03F
-- [-1.0, -1.0, 1.0, 1.0] (LE): 47500003E6100000 000000000000F0BF 000000000000F03F 000000000000F0BF 000000000000F03F

CREATE TABLE beta (location TEXT NOT NULL, geom BLOB NOT NULL);
INSERT INTO beta VALUES
    ('https://example.com/b.tif', X'47500003E61000000000000000000000000000000000F03F0000000000000000000000000000F03F');

CREATE TABLE alpha (location TEXT NOT NULL, geom BLOB NOT NULL);
INSERT INTO alpha VALUES
    ('https://example.com/a.tif', X'47500003E61000000000000000000000000000000000F03F0000000000000000000000000000F03F');

-- Big-endian XY envelope (flags=0x02) for [-2.0, 48.0, 4.0, 52.0] with lowercase 'epsg' SRS 4327.
CREATE TABLE big_endian (location TEXT NOT NULL, geom BLOB NOT NULL);
INSERT INTO big_endian VALUES
    ('https://example.com/be.tif', X'47500002000010E6C00000000000000040100000000000004048000000000000404A000000000000');

CREATE TABLE "tile ""layer""" ("file path" TEXT NOT NULL, "the geom" BLOB NOT NULL);
INSERT INTO "tile ""layer""" VALUES
    ('https://example.com/a.tif', X'47500003E61000000000000000000000000000000000F03F0000000000000000000000000000F03F');

CREATE TABLE vsi_locations (location TEXT NOT NULL, geom BLOB NOT NULL);
INSERT INTO vsi_locations VALUES
    ('/vsis3/my-bucket/a.tif', X'47500003E6100000000000000000F0BF000000000000F03F000000000000F0BF000000000000F03F'),
    ('/vsigs/my-bucket/b.tif', X'47500003E6100000000000000000F0BF000000000000F03F000000000000F0BF000000000000F03F'),
    ('/vsiaz/my-container/c.tif', X'47500003E6100000000000000000F0BF000000000000F03F000000000000F0BF000000000000F03F'),
    ('/vsicurl/https://user:pass@example.com/d.tif?sig=secret#frag', X'47500003E6100000000000000000F0BF000000000000F03F000000000000F0BF000000000000F03F'),
    ('relative/local.tif', X'47500003E6100000000000000000F0BF000000000000F03F000000000000F0BF000000000000F03F');

CREATE TABLE mercator (location TEXT NOT NULL, geom BLOB NOT NULL);
INSERT INTO mercator VALUES
    ('https://example.com/a.tif', X'47500003E61000000000000000000000000000000000F03F0000000000000000000000000000F03F');

CREATE TABLE empty_layer (location TEXT NOT NULL, geom BLOB NOT NULL);

CREATE TABLE fp_bad_magic (location TEXT NOT NULL, geom BLOB NOT NULL);
INSERT INTO fp_bad_magic VALUES ('https://example.com/bad.tif', X'5858000300000000');

CREATE TABLE fp_empty (location TEXT NOT NULL, geom BLOB NOT NULL);
INSERT INTO fp_empty VALUES ('https://example.com/bad.tif', X'4750001300000000');

CREATE TABLE fp_no_envelope (location TEXT NOT NULL, geom BLOB NOT NULL);
INSERT INTO fp_no_envelope VALUES ('https://example.com/bad.tif', X'4750000100000000');

CREATE TABLE fp_truncated (location TEXT NOT NULL, geom BLOB NOT NULL);
INSERT INTO fp_truncated VALUES ('https://example.com/bad.tif', X'4750000300000000010203');

CREATE TABLE bad_vsi (location TEXT NOT NULL, geom BLOB NOT NULL);
INSERT INTO bad_vsi VALUES
    ('/vsizip/archive.zip/a.tif', X'47500003E61000000000000000000000000000000000F03F0000000000000000000000000000F03F');

CREATE TABLE signed_url (location TEXT NOT NULL, geom BLOB NOT NULL);
INSERT INTO signed_url VALUES
    ('https://user:pw@example.com/fail.tif?sig=1', X'47500003E61000000000000000000000000000000000F03F0000000000000000000000000000F03F');

-- Envelope [-122.5, 37.75, -122.375, 37.875] enclosing tests/fixtures/cog/warped/utm.tif.
CREATE TABLE utm (location TEXT NOT NULL, geom BLOB NOT NULL);
INSERT INTO utm VALUES
    ('https://example.com/utm.tif', X'47500003E61000000000000000A05EC00000000000985EC00000000000E042400000000000F04240');