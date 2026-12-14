CREATE TABLE gpkg_spatial_ref_sys (
    srs_id INTEGER PRIMARY KEY,
    organization TEXT NOT NULL,
    organization_coordsys_id INTEGER NOT NULL
);

CREATE TABLE gpkg_contents (
    table_name TEXT PRIMARY KEY,
    data_type TEXT NOT NULL
);

CREATE TABLE gpkg_geometry_columns (
    table_name TEXT PRIMARY KEY,
    column_name TEXT NOT NULL,
    srs_id INTEGER NOT NULL
);

INSERT INTO gpkg_spatial_ref_sys (srs_id, organization, organization_coordsys_id) VALUES
    (4326, 'EPSG', 4326),
    (4327, 'epsg', 4326),
    (3857, 'EPSG', 3857);