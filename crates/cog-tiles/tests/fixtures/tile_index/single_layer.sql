INSERT INTO gpkg_contents (table_name, data_type) VALUES ('tiles', 'features');
INSERT INTO gpkg_geometry_columns (table_name, column_name, srs_id) VALUES ('tiles', 'geom', 4326);

CREATE TABLE tiles (
    location TEXT NOT NULL,
    geom BLOB NOT NULL
);

-- GeoPackage binary headers: 'GP', version=0, flags=0x03 (little-endian XY envelope), srs_id=4326,
-- followed by [min_x, max_x, min_y, max_y] as IEEE-754 little-endian f64.
INSERT INTO tiles (location, geom) VALUES
    -- [-10.0, 10.0, 10.0, 20.0]
    ('https://example.com/first.tif', X'47500003E610000000000000000024C0000000000000244000000000000024400000000000003440'),
    -- [100.0, -20.0, 110.0, -10.0]
    ('https://example.com/far.tif', X'47500003E610000000000000000059400000000000805B4000000000000034C000000000000024C0'),
    -- [-5.0, 12.0, 15.0, 25.0]
    ('https://example.com/second.tif', X'47500003E610000000000000000014C00000000000002E4000000000000028400000000000003940');