use std::fs::File;
use std::path::{Path, PathBuf};

use martin_tile_utils::Encoding;
use pmtiles::{CallerKey, Compression, PmTilesStreamWriter, PmTilesWriter, TileType};
use serde_json::Value;
use tilejson::{Bounds, Center, TileJSON};

use super::{EncodedTile, TileSink};
use crate::{TileFormat, TileGenError, TileGenResult, TileOrder};

/// Keys an edit cannot change: the writer sets `format` and the header records the format and compression,
/// `tilejson`, `tiles`, `data` and `grids` describe a served `TileJSON` rather than the archive, and the rest exist
/// only in `MBTiles`.
const RESERVED_KEYS: &[&str] = &[
    "tilejson",
    "tiles",
    "data",
    "grids",
    "scheme",
    "format",
    "compression",
    "json",
    "hash_algorithm",
    "agg_tiles_hash",
    "agg_tiles_hash_before_apply",
    "agg_tiles_hash_after_apply",
];

/// Keys the header holds, which readers take from it whatever the JSON metadata says.
const HEADER_KEYS: &[&str] = &["minzoom", "maxzoom", "bounds", "center"];

/// A `--set-meta` or `--delete-meta` the archive cannot store.
#[derive(thiserror::Error, Debug)]
pub enum MetadataEditError {
    #[error("`--set-meta` and `--delete-meta` cannot edit `{0}` in `.pmtiles` output")]
    Reserved(String),
    #[error("`--delete-meta {0}` has no effect on `.pmtiles` output: readers take `{0}` from its header")]
    HeaderKey(String),
    #[error("`--set-meta {key}={value}`: {reason}")]
    BadValue { key: String, value: String, reason: String },
}

/// The `--set-meta` and `--delete-meta` edits of a `PMTiles` archive's metadata: deletes, then sets, applied after
/// the computed metadata, as in `MBTiles` output. Setting a key the header holds changes the header too.
#[derive(Clone, Debug, Default)]
pub struct PmtilesMetadataEdits {
    set: Vec<(String, String)>,
    delete: Vec<String>,
}

impl PmtilesMetadataEdits {
    /// Checks the edits before a run, so a bad one fails before any tile is rendered.
    ///
    /// # Errors
    ///
    /// If a key is one the archive cannot store, deletes a key its header holds, or sets a value its key cannot
    /// take, such as `minzoom=x`.
    pub fn new(set: Vec<(String, String)>, delete: Vec<String>) -> Result<Self, MetadataEditError> {
        if let Some(key) = delete.iter().find(|key| HEADER_KEYS.contains(&key.as_str())) {
            return Err(MetadataEditError::HeaderKey(key.clone()));
        }
        let edits = Self { set, delete };
        edits.apply(&mut tilejson::tilejson! { tiles: vec![] })?;
        Ok(edits)
    }

    fn apply(&self, metadata: &mut TileJSON) -> Result<(), MetadataEditError> {
        for key in &self.delete {
            delete_key(metadata, key)?;
        }
        for (key, value) in &self.set {
            set_key(metadata, key, value)?;
        }
        Ok(())
    }
}

fn delete_key(metadata: &mut TileJSON, key: &str) -> Result<(), MetadataEditError> {
    match key {
        "name" => metadata.name = None,
        "version" => metadata.version = None,
        "description" => metadata.description = None,
        "attribution" => metadata.attribution = None,
        "legend" => metadata.legend = None,
        "template" => metadata.template = None,
        "fillzoom" => metadata.fillzoom = None,
        "vector_layers" => metadata.vector_layers = None,
        _ if RESERVED_KEYS.contains(&key) => return Err(MetadataEditError::Reserved(key.to_owned())),
        _ => {
            metadata.other.remove(key);
        }
    }
    Ok(())
}

/// Sets `key` as `MBTiles` reads its metadata: the `TileJSON` fields parsed to their types, other keys as text.
fn set_key(metadata: &mut TileJSON, key: &str, value: &str) -> Result<(), MetadataEditError> {
    fn parsed<T, E: std::fmt::Display>(key: &str, value: &str, parsed: Result<T, E>) -> Result<T, MetadataEditError> {
        parsed.map_err(|err| MetadataEditError::BadValue {
            key: key.to_owned(),
            value: value.to_owned(),
            reason: err.to_string(),
        })
    }
    let text = Some(value.to_owned());
    match key {
        "name" => metadata.name = text,
        "version" => metadata.version = text,
        "description" => metadata.description = text,
        "attribution" => metadata.attribution = text,
        "legend" => metadata.legend = text,
        "template" => metadata.template = text,
        "minzoom" => metadata.minzoom = Some(parsed(key, value, value.parse())?),
        "maxzoom" => metadata.maxzoom = Some(parsed(key, value, value.parse())?),
        "fillzoom" => metadata.fillzoom = Some(parsed(key, value, value.parse())?),
        "bounds" => metadata.bounds = Some(parsed(key, value, value.parse::<Bounds>())?),
        "center" => metadata.center = Some(parsed(key, value, value.parse::<Center>())?),
        "vector_layers" => metadata.vector_layers = Some(parsed(key, value, serde_json::from_str(value))?),
        _ if RESERVED_KEYS.contains(&key) => return Err(MetadataEditError::Reserved(key.to_owned())),
        _ => {
            metadata.other.insert(key.to_owned(), Value::String(value.to_owned()));
        }
    }
    Ok(())
}

/// Writes a new `PMTiles` v3 archive in Hilbert order, clustered, with the engine's dedup keys
/// deciding which tiles share content, so the writer neither hashes every tile nor remembers it.
pub struct PmtilesSink {
    writer: PmTilesStreamWriter<File, CallerKey<u64>>,
    edits: PmtilesMetadataEdits,
}

impl PmtilesSink {
    /// An archive that stores the computed metadata unedited.
    pub fn create(path: &Path, format: TileFormat, encoding: Encoding) -> TileGenResult<Self> {
        Self::create_with(path, format, encoding, PmtilesMetadataEdits::default())
    }

    /// An archive that stores the computed metadata with `edits`.
    pub fn create_with(
        path: &Path,
        format: TileFormat,
        encoding: Encoding,
        edits: PmtilesMetadataEdits,
    ) -> TileGenResult<Self> {
        let compression = match encoding {
            Encoding::Uncompressed | Encoding::Internal => Compression::None,
            Encoding::Gzip => Compression::Gzip,
            Encoding::Brotli => Compression::Brotli,
            Encoding::Zstd => Compression::Zstd,
            Encoding::Zlib => return Err(TileGenError::UnsupportedEncoding(encoding)),
        };
        let tile_type = match format {
            TileFormat::Mlt => TileType::Mlt,
            TileFormat::Mvt => TileType::Mvt,
        };
        let file = File::create_new(path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                TileGenError::OutputNotEmpty(PathBuf::from(path))
            } else {
                e.into()
            }
        })?;
        let writer = PmTilesWriter::new(tile_type)
            .precompressed(compression)
            .dedup_by_key::<u64>()
            .create(file)?;
        Ok(Self { writer, edits })
    }
}

impl TileSink for PmtilesSink {
    fn tile_order(&self) -> TileOrder {
        TileOrder::Hilbert
    }

    fn write_all(&mut self, batches: &mut dyn Iterator<Item = TileGenResult<Vec<EncodedTile>>>) -> TileGenResult<()> {
        for batch in batches {
            for tile in batch? {
                let coord = pmtiles::TileCoord::new(tile.coord.z(), tile.coord.x(), tile.coord.y())?;
                self.writer.add_tile(coord, &tile.data, tile.dedup_key)?;
            }
        }
        Ok(())
    }

    fn finish(mut self, metadata: &TileJSON) -> TileGenResult<()> {
        let mut metadata = metadata.clone();
        self.edits.apply(&mut metadata)?;
        self.writer
            .set_metadata(serde_json::to_string(&metadata).map_err(std::io::Error::other)?);
        let (min, max) = (metadata.minzoom.unwrap_or(0), metadata.maxzoom.unwrap_or(0));
        self.writer.set_zoom_range(min, max);
        let bounds = metadata.bounds.unwrap_or_default();
        self.writer
            .set_bounds(bounds.left, bounds.bottom, bounds.right, bounds.top);
        let center = metadata.center.unwrap_or_else(|| {
            Center::new(
                f64::midpoint(bounds.left, bounds.right),
                f64::midpoint(bounds.bottom, bounds.top),
                min,
            )
        });
        self.writer.set_center(center.longitude, center.latitude, center.zoom);
        Ok(self.writer.finalize()?)
    }
}

#[cfg(test)]
mod tests {
    use martin_tile_utils::TileCoord;

    use super::*;

    #[test]
    fn refuses_zlib_and_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.pmtiles");
        let mlt = TileFormat::Mlt;
        assert!(matches!(
            PmtilesSink::create(&path, mlt, Encoding::Zlib),
            Err(TileGenError::UnsupportedEncoding(_))
        ));
        drop(PmtilesSink::create(&path, mlt, Encoding::Gzip).unwrap());
        assert!(matches!(
            PmtilesSink::create(&path, mlt, Encoding::Gzip),
            Err(TileGenError::OutputNotEmpty(_))
        ));
    }

    #[test]
    fn writes_tiles_with_shared_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.pmtiles");
        let mut sink = PmtilesSink::create(&path, TileFormat::Mvt, Encoding::Uncompressed).unwrap();
        let tile = |x, y, data: &[u8], dedup_key| EncodedTile {
            coord: TileCoord::new_unchecked(1, x, y),
            data: data.to_vec(),
            dedup_key,
        };
        // In Hilbert order, as the engine writes them.
        let batch = vec![
            tile(0, 0, b"fill", Some(1)),
            tile(0, 1, b"fill", Some(1)),
            tile(1, 1, b"edge", None),
        ];
        sink.write_all(&mut std::iter::once(Ok(batch))).unwrap();
        let mut metadata = tilejson::tilejson! { tiles: vec![] };
        (metadata.minzoom, metadata.maxzoom) = (Some(1), Some(1));
        sink.finish(&metadata).unwrap();
        let header = pmtiles::Header::try_from_bytes(std::fs::read(&path).unwrap().into()).unwrap();
        assert_eq!(header.n_addressed_tiles().map(u64::from), Some(3));
        assert_eq!(header.n_tile_entries().map(u64::from), Some(2));
        assert_eq!(header.n_tile_contents().map(u64::from), Some(2));
        assert!(header.clustered());
    }

    #[test]
    fn edits_the_metadata_and_the_header_keys_it_sets() {
        let edits = PmtilesMetadataEdits::new(
            vec![
                ("attribution".to_owned(), "© OSM".to_owned()),
                ("maxzoom".to_owned(), "3".to_owned()),
                ("center".to_owned(), "10,20,2".to_owned()),
                ("custom".to_owned(), "value".to_owned()),
            ],
            vec!["generator".to_owned(), "description".to_owned()],
        )
        .unwrap();
        let mut metadata = tilejson::tilejson! { tiles: vec![] };
        (metadata.minzoom, metadata.maxzoom) = (Some(1), Some(1));
        metadata.description = Some("computed".to_owned());
        metadata.other.insert("generator".to_owned(), "martin".into());
        edits.apply(&mut metadata).unwrap();
        insta::assert_snapshot!(serde_json::to_string_pretty(&metadata).unwrap(), @r#"
        {
          "tilejson": "3.0.0",
          "tiles": [],
          "attribution": "© OSM",
          "center": [
            10.0,
            20.0,
            2
          ],
          "maxzoom": 3,
          "minzoom": 1,
          "custom": "value"
        }
        "#);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.pmtiles");
        let sink = PmtilesSink::create_with(&path, TileFormat::Mvt, Encoding::Uncompressed, edits).unwrap();
        let mut computed = tilejson::tilejson! { tiles: vec![] };
        (computed.minzoom, computed.maxzoom) = (Some(1), Some(1));
        sink.finish(&computed).unwrap();
        let header = pmtiles::Header::try_from_bytes(std::fs::read(&path).unwrap().into()).unwrap();
        assert_eq!((header.min_zoom, header.max_zoom), (1, 3));
        let center = (header.center_longitude, header.center_latitude, header.center_zoom);
        assert_eq!(center, (10.0, 20.0, 2));
    }

    #[test]
    fn the_header_center_is_the_metadata_center_else_the_middle_of_the_bounds() {
        let header_center = |center: Option<Center>| {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("out.pmtiles");
            let sink = PmtilesSink::create(&path, TileFormat::Mvt, Encoding::Uncompressed).unwrap();
            let mut metadata = tilejson::tilejson! { tiles: vec![] };
            (metadata.minzoom, metadata.maxzoom) = (Some(2), Some(5));
            metadata.bounds = Some(Bounds::new(0.0, 0.0, 10.0, 20.0));
            metadata.center = center;
            sink.finish(&metadata).unwrap();
            let header = pmtiles::Header::try_from_bytes(std::fs::read(&path).unwrap().into()).unwrap();
            (header.center_longitude, header.center_latitude, header.center_zoom)
        };
        assert_eq!(header_center(Some(Center::new(1.0, 2.0, 4))), (1.0, 2.0, 4));
        assert_eq!(header_center(None), (5.0, 10.0, 2));
    }

    #[test]
    fn refuses_edits_the_archive_cannot_store() {
        let set = |key: &str, value: &str| PmtilesMetadataEdits::new(vec![(key.to_owned(), value.to_owned())], vec![]);
        let delete = |key: &str| PmtilesMetadataEdits::new(vec![], vec![key.to_owned()]);
        let errors = [
            set("agg_tiles_hash", "x"),
            set("tiles", "x"),
            set("bounds", "1,2,3"),
            set("vector_layers", "{}"),
            delete("maxzoom"),
            delete("format"),
        ]
        .map(|result| result.unwrap_err().to_string());
        insta::assert_debug_snapshot!(errors, @r#"
        [
            "`--set-meta` and `--delete-meta` cannot edit `agg_tiles_hash` in `.pmtiles` output",
            "`--set-meta` and `--delete-meta` cannot edit `tiles` in `.pmtiles` output",
            "`--set-meta bounds=1,2,3`: Incorrect number of values. Bounds expects four f64 values.",
            "`--set-meta vector_layers={}`: invalid type: map, expected a sequence at line 1 column 0",
            "`--delete-meta maxzoom` has no effect on `.pmtiles` output: readers take `maxzoom` from its header",
            "`--set-meta` and `--delete-meta` cannot edit `format` in `.pmtiles` output",
        ]
        "#);
    }
}
