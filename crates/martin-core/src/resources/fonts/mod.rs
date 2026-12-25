//! Font processing and serving for map tile rendering.
//!
//! Provides font discovery, cataloging, and SDF (Signed Distance Field) glyph generation
//! in Protocol Buffer format for map rendering clients. Operates on 256-character Unicode
//! ranges (e.g., 0-255, 256-511) for efficient caching.
//!
//! # Usage
//!
//! ```rust,no_run
//! use martin_core::fonts::FontSources;
//! use std::path::PathBuf;
//!
//! let mut sources = FontSources::default();
//! sources.recursively_add_directory("/usr/share/fonts".into()).unwrap();
//! let font_data = sources.get_font_range("Arial,Helvetica", 0, 255).unwrap();
//! ```

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsStr;
use std::fmt::{self, Debug};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use bit_set::BitSet;
use dashmap::{DashMap, Entry};
use itertools::Itertools as _;
use jiff::Timestamp;
use memmap2::Mmap;
use pbf_font_tools::freetype::{Face, Library, ffi};
use pbf_font_tools::prost::Message as _;
use pbf_font_tools::{Fontstack, Glyphs, render_sdf_glyph};
use regex::Regex;
use serde::{Deserialize, Serialize};
use strum::VariantNames as _;
use tracing::{debug, info, instrument, warn};

use crate::{SourceId, walk_files};

/// Maximum Unicode codepoint supported.
///
/// Although U+FFFF covers the Basic Multilingual Plane, the Unicode standard
/// allows to use up to U+10FFFF, including for private use.
/// (cf. <https://en.wikipedia.org/wiki/Unicode_block>)
const MAX_UNICODE_CP: u32 = 0x0010_FFFF;
/// Size of each Unicode codepoint range (256 characters).
const CP_RANGE_SIZE: usize = 256;
/// Font size in pixels for SDF glyph rendering.
const FONT_SIZE: usize = 24;
/// Font height in `FreeType`'s 26.6 fixed-point format.
#[expect(clippy::cast_possible_wrap, reason = "FONT_SIZE << 6 is not wrapping")]
const CHAR_HEIGHT: isize = (FONT_SIZE as isize) << 6;
/// Buffer size in pixels around each glyph for SDF calculation.
const BUFFER_SIZE: usize = 3;
/// Radius in pixels for SDF distance calculation.
const RADIUS: usize = 8;
/// Cutoff threshold for SDF generation (0.0 to 1.0).
const CUTOFF: f64 = 0.25_f64;

/// Maximum number of distinct font ids accepted in a single request.
const MAX_FONT_IDS_PER_REQUEST: usize = 128;

/// Deduplicates a comma-separated font id list, preserving order (font order
/// affects rendering priority, so unlike sprites this must not sort).
fn split_and_dedup_ids(ids: &str) -> Vec<&str> {
    let mut seen = HashSet::new();
    ids.split(',').filter(|id| seen.insert(*id)).collect()
}

mod error;
pub use crate::resources::fonts::error::FontError;

mod cache;
pub use crate::resources::fonts::cache::{FontCache, FontCacheKey, NO_FONT_CACHE, OptFontCache};

/// Glyph information: (codepoints, count, ranges, first, last).
type GetGlyphInfo = (BitSet, u32, Vec<(usize, usize)>, usize, usize);

/// Extracts available codepoints from a font face.
///
/// Returns `None` if the font contains no usable glyphs.
fn get_available_codepoints(face: &Face) -> Option<GetGlyphInfo> {
    let mut codepoints = BitSet::new();
    let mut spans = Vec::new();
    let mut first: Option<usize> = None;
    let mut last = 0;

    for (cp, _) in face.chars() {
        codepoints.insert(cp);
        if let Some(start) = first {
            if cp != last + 1 {
                spans.push((start, last));
                first = Some(cp);
            }
        } else {
            first = Some(cp);
        }
        last = cp;
    }

    spans.push((first?, last));
    let count = u32::try_from(face.num_glyphs()).unwrap_or(0);
    let (start, _) = *spans.first()?;
    Some((codepoints, count, spans, start, last))
}

/// Catalog mapping font names to metadata (e.g., "Arial" -> `CatalogFontEntry`).
pub type FontCatalog = BTreeMap<String, CatalogFontEntry>;

/// Source font file container format.
///
/// The string serialization (serde and `strum`) is the lowercase file
/// extension, so [`FontFormat::VARIANTS`] doubles as the list of recognised
/// font extensions and [`str::parse`] maps an extension back to a variant.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, strum::EnumString, strum::VariantNames)]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase")]
#[cfg_attr(feature = "unstable-schemas", derive(schemars::JsonSchema, utoipa::ToSchema))]
pub enum FontFormat {
    /// `OpenType` font (`.otf`)
    Otf,
    /// `TrueType` font (`.ttf`)
    Ttf,
    /// `TrueType` collection (`.ttc`)
    Ttc,
}

/// Font metadata including family, style, glyph count, and Unicode range.
#[serde_with::skip_serializing_none]
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "unstable-schemas", derive(schemars::JsonSchema, utoipa::ToSchema))]
pub struct CatalogFontEntry {
    /// Font family name (e.g., "Arial").
    pub family: String,
    /// Font style (e.g., "Bold", "Italic").
    ///
    /// None for regular style.
    pub style: Option<String>,
    /// Total number of glyphs in this font.
    pub glyphs: u32,
    /// First Unicode codepoint available.
    pub start: usize,
    /// Last Unicode codepoint available.
    pub end: usize,
    /// Source font file container format.
    pub format: Option<FontFormat>,
    /// Timestamp of the source font file's last modification.
    #[cfg_attr(feature = "unstable-schemas", schemars(with = "Option<String>", extend("format" = "date-time")))]
    pub last_modified_at: Option<Timestamp>,
}

/// Thread-safe font manager for discovery, cataloging, and serving fonts as Protocol Buffers.
#[derive(Debug, Clone, Default)]
pub struct FontSources {
    /// Map of font name to font source data.
    fonts: DashMap<String, FontSource>,
    /// Map of alias name to the font names it combines, in fallback order.
    aliases: DashMap<String, Vec<String>>,
}

impl FontSources {
    /// Discovers and loads fonts from the specified directory by recursively scanning for `.ttf`, `.otf`, and `.ttc` files.
    pub fn recursively_add_directory(&mut self, path: PathBuf) -> Result<(), FontError> {
        let lib = Library::init()?;
        discover_fonts(&lib, path, &mut self.fonts)
    }

    /// Registers a named font stack that serves the given fonts combined, in fallback order.
    ///
    /// Every member must name an already discovered font, not another alias.
    /// An alias may share the name of a discovered font it references.
    /// Requests for such a name serve the alias.
    pub fn add_alias(&self, name: String, fonts: Vec<String>) -> Result<(), FontError> {
        if name.is_empty() || name.contains(',') {
            return Err(FontError::InvalidAliasName(name));
        }
        if fonts.is_empty() {
            return Err(FontError::EmptyAlias(name));
        }
        if fonts.len() > MAX_FONT_IDS_PER_REQUEST {
            return Err(FontError::TooManyFontsInAlias {
                alias: name,
                requested: fonts.len(),
                max: MAX_FONT_IDS_PER_REQUEST,
            });
        }
        for font in &fonts {
            if self.aliases.contains_key(font) {
                return Err(FontError::AliasWithinAlias {
                    alias: name,
                    font: font.clone(),
                });
            }
            if !self.fonts.contains_key(font) {
                return Err(FontError::AliasFontNotFound {
                    alias: name,
                    font: font.clone(),
                });
            }
        }
        if self.fonts.contains_key(&name) {
            info!(
                font.alias = %name,
                "Font alias shadows a font of the same name; requests for it will serve the alias"
            );
        }
        info!(
            font.alias = %name,
            font.names = %fonts.join(", "),
            "Configured font alias"
        );
        self.aliases.insert(name, fonts);
        Ok(())
    }

    /// Replaces every alias in a comma-separated font id list with its member
    /// fonts, preserving order and deduplicating.
    fn expanded_ids(&self, ids: &str) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut expanded = Vec::new();
        for id in split_and_dedup_ids(ids) {
            if let Some(alias) = self.aliases.get(id) {
                for font in alias.value() {
                    if seen.insert(font.clone()) {
                        expanded.push(font.clone());
                    }
                }
            } else if seen.insert(id.to_owned()) {
                expanded.push(id.to_owned());
            }
        }
        expanded
    }

    /// The cache key of a glyph range request, with aliases expanded to their member fonts.
    ///
    /// Resolves names through the registered fonts and never interns one, so request input cannot grow the id table.
    /// Equivalent fontstacks (aliases, repeated fonts) share one key, and invalidating a font reaches every key holding it.
    ///
    /// # Errors
    ///
    /// The same errors, in the same order, as [`Self::get_font_range`] reports for the range and the font names.
    #[instrument(
        level = "debug",
        skip(self),
        fields(
            font.fontstack = %ids,
            font.range.start = start,
            font.range.end = end,
        ),
        err(Debug),
    )]
    pub fn cache_key(&self, ids: &str, start: u32, end: u32) -> Result<FontCacheKey, FontError> {
        check_range(start, end)?;
        let fonts = self.resolve(ids)?;
        Ok(FontCacheKey::new(
            fonts.into_iter().map(|(_, id)| id).collect(),
            start,
            end,
        ))
    }

    /// The registered fonts a request names, aliases expanded, in fallback order without repeats.
    fn resolve(&self, ids: &str) -> Result<Vec<(String, SourceId)>, FontError> {
        let unique_ids = self.expanded_ids(ids);
        if unique_ids.len() > MAX_FONT_IDS_PER_REQUEST {
            return Err(FontError::TooManyFontIds {
                requested: unique_ids.len(),
                max: MAX_FONT_IDS_PER_REQUEST,
            });
        }
        unique_ids
            .into_iter()
            .map(|id| match self.fonts.get(&id).map(|font| font.id) {
                Some(font) => Ok((id, font)),
                None => Err(FontError::FontNotFound(id)),
            })
            .collect()
    }

    /// Returns a catalog of all loaded fonts and aliases.
    ///
    /// An alias is listed under its own name.
    /// The `glyphs` value of an alias counts the distinct codepoints its member fonts cover.
    #[must_use]
    pub fn get_catalog(&self) -> FontCatalog {
        let mut catalog: FontCatalog = self
            .fonts
            .iter()
            .map(|v| (v.key().clone(), v.catalog_entry.clone()))
            .collect();
        for alias in &self.aliases {
            let mut codepoints = BitSet::new();
            let mut start = usize::MAX;
            let mut end = 0;
            for font in alias.value() {
                if let Some(font) = self.fonts.get(font) {
                    codepoints.union_with(&font.codepoints);
                    start = start.min(font.catalog_entry.start);
                    end = end.max(font.catalog_entry.end);
                }
            }
            let glyphs = u32::try_from(codepoints.count()).unwrap_or(u32::MAX);
            catalog.insert(
                alias.key().clone(),
                CatalogFontEntry {
                    family: alias.key().clone(),
                    style: None,
                    glyphs,
                    start,
                    end,
                    format: None,
                    last_modified_at: None,
                },
            );
        }
        catalog
    }

    /// Generates Protocol Buffer encoded font data for a 256-character Unicode range.
    ///
    /// Combines multiple fonts (comma-separated) with later fonts filling gaps.
    /// Ids may name aliases registered via [`Self::add_alias`], which expand to their member fonts.
    /// Range must be exactly 256 characters (e.g., 0-255, 256-511).
    #[instrument(
        level = "debug",
        skip(self),
        fields(
            font.fontstack = %ids,
            font.range.start = start,
            font.range.end = end,
        ),
        err(Debug),
    )]
    pub fn get_font_range(&self, ids: &str, start: u32, end: u32) -> Result<Vec<u8>, FontError> {
        check_range(start, end)?;
        let fonts = self.resolve(ids)?;

        if fonts.is_empty() {
            return Ok(Vec::new());
        }

        let lib = Library::init()?;
        let mut stack = Fontstack::default();
        // Offsets into the range of the codepoints an earlier font in the stack already supplied.
        let mut supplied = BitSet::with_capacity(CP_RANGE_SIZE);

        for (id, _) in &fonts {
            let Some(font) = self.fonts.get(id) else {
                continue;
            };

            if stack.name.is_empty() {
                id.clone_into(&mut stack.name);
            } else {
                let name = &mut stack.name;
                name.push_str(", ");
                name.push_str(id);
            }

            let face = open_face(&lib, &font.path, font.face_index, font.data.as_ref())?;

            // FreeType conventions: char width or height of zero means "use the same value"
            // and setting both resolution values to zero results in the default value
            // of 72 dpi.
            //
            // See https://www.freetype.org/freetype2/docs/reference/ft2-base_interface.html#ft_set_char_size
            // and https://www.freetype.org/freetype2/docs/tutorial/step1.html for details.
            face.set_char_size(0, CHAR_HEIGHT, 0, 0)?;

            for codepoint in start..=end {
                if !font.codepoints.contains(codepoint as usize) || !supplied.insert((codepoint - start) as usize) {
                    continue;
                }
                let g = render_sdf_glyph(&face, codepoint, BUFFER_SIZE, RADIUS, CUTOFF)?;
                stack.glyphs.push(g);
            }
        }

        stack.range = format!("{start}-{end}");

        let mut glyphs = Glyphs::default();
        glyphs.stacks.push(stack);
        Ok(glyphs.encode_to_vec())
    }
}

/// Checks that `start..=end` is one whole range of [`CP_RANGE_SIZE`] codepoints.
#[expect(clippy::cast_possible_truncation, reason = "CP_RANGE_SIZE is 256")]
fn check_range(start: u32, end: u32) -> Result<(), FontError> {
    if start > MAX_UNICODE_CP || end > MAX_UNICODE_CP {
        return Err(FontError::InvalidFontRangeStartEnd { start, end });
    }
    if start > end {
        return Err(FontError::InvalidFontRangeStartEnd { start, end });
    }
    if !start.is_multiple_of(CP_RANGE_SIZE as u32) {
        return Err(FontError::InvalidFontRangeStart(start));
    }
    if end % (CP_RANGE_SIZE as u32) != (CP_RANGE_SIZE as u32 - 1) {
        return Err(FontError::InvalidFontRangeEnd(end));
    }
    if (end - start) != (CP_RANGE_SIZE as u32 - 1) {
        return Err(FontError::InvalidFontRange(start, end));
    }
    Ok(())
}

/// A font file mapped into memory, for fonts that `FreeType` cannot open by path.
///
/// `FreeType`'s Windows build treats the file name it is given as an ANSI string in the active code
/// page rather than UTF-8, so a non-ASCII path (e.g. `C:\字体\思源黑体.ttf`) fails with
/// `CannotOpenResource`. `freetype-rs` additionally rejects non-UTF-8 `OsStr` paths on every platform.
/// Opening the file ourselves and handing `FT_New_Memory_Face` a pointer to the mapping sidesteps
/// path encoding entirely, and - unlike reading the file into a `Vec` - it does not copy the font:
/// the pages stay file-backed, so all faces of a file share them and the OS can drop them under
/// memory pressure. Only fonts whose path failed are mapped, so ASCII-only font directories pay
/// nothing.
#[derive(Clone)]
struct FontData {
    /// Read-only mapping of the font file, shared by every face of that file.
    map: Arc<Mmap>,
    /// Length of `map`, already narrowed to the width `FT_New_Memory_Face` takes.
    len: ffi::FT_Long,
}

impl FontData {
    #[expect(
        unsafe_code,
        reason = "`memmap2` has no safe constructor; the mapping is read-only and stays mapped for the server's lifetime"
    )]
    fn open(path: &Path) -> std::io::Result<Self> {
        let file = std::fs::File::open(path)?;
        // SAFETY: the mapping is read-only. `memmap2` requires that the file is not modified or
        // truncated while it is mapped, which holds for a font file installed for a running server.
        let map = unsafe { Mmap::map(&file)? };
        let Ok(len) = ffi::FT_Long::try_from(map.len()) else {
            return Err(std::io::Error::other("font file is too large for FreeType"));
        };
        Ok(Self {
            map: Arc::new(map),
            len,
        })
    }
}

impl Debug for FontData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FontData({} bytes)", self.map.len())
    }
}

/// Internal font source data including path, face index, and available codepoints.
#[derive(Clone, Debug)]
pub struct FontSource {
    /// The interned font name.
    id: SourceId,
    /// Path to the font file.
    path: PathBuf,
    /// Font file contents, present only when the file could not be opened by path.
    ///
    /// See [`FontData`] for why this is needed.
    data: Option<FontData>,
    /// Face index within the font file (for .ttc collections).
    face_index: isize,
    /// Unicode codepoints this font supports.
    codepoints: Arc<BitSet>,
    /// Font metadata for the catalog.
    catalog_entry: CatalogFontEntry,
}

/// Opens face `face_index` of a font, from the mapping when the file could not be opened by path.
fn open_face(lib: &Library, path: &Path, face_index: isize, data: Option<&FontData>) -> Result<Face, FontError> {
    match data {
        Some(data) => memory_face(lib, data, face_index),
        None => Ok(lib.new_face(path, face_index)?),
    }
}

/// Opens a face straight from `data`, never touching the file name.
#[expect(
    unsafe_code,
    reason = "`freetype-rs` exposes no safe way to open a face from a borrowed buffer; the FFI calls \
              here are the ones `Library::new_memory_face` performs, minus the copy"
)]
fn memory_face(lib: &Library, data: &FontData, face_index: isize) -> Result<Face, FontError> {
    let Ok(face_index) = ffi::FT_Long::try_from(face_index) else {
        return Err(pbf_font_tools::freetype::Error::InvalidArgument.into());
    };
    let mut face = std::ptr::null_mut();
    // SAFETY: the mapping outlives the returned face - every caller keeps the [`FontSource`] that
    // owns `data` alive while it uses the face, which is what `FT_New_Memory_Face` requires.
    let err = unsafe { ffi::FT_New_Memory_Face(lib.raw(), data.map.as_ptr(), data.len, face_index, &raw mut face) };
    if err != ffi::FT_Err_Ok {
        return Err(pbf_font_tools::freetype::Error::from(err).into());
    }
    // SAFETY: `err` was `FT_Err_Ok`, so `face` is a live face; `Face::from_raw` takes the library
    // reference the face needs, and the bytes stay alive through `data`.
    Ok(unsafe { Face::from_raw(lib.raw(), face, None) })
}

/// Opens the first face of a font file, falling back to a memory mapping when `FreeType` cannot open it by path.
///
/// The fallback covers non-ASCII paths on Windows (see [`FontData`]) and non-UTF-8 paths anywhere.
/// On success, the returned [`FontData`] is `Some` when the fallback was taken, so that later face
/// lookups for the same file reuse the same mapping.
fn open_first_face(lib: &Library, path: &Path) -> Result<(Face, Option<FontData>), FontError> {
    match lib.new_face(path, 0) {
        Ok(face) => Ok((face, None)),
        Err(path_err) => {
            // CannotOpenResource: FreeType could not find the file - typically the ANSI/UTF-8 mismatch
            // on Windows. InvalidPath: the path is not valid UTF-8, which freetype-rs rejects up front.
            // Anything else (corrupt font, missing table, out of memory) is a real problem, so report it.
            if path_err != pbf_font_tools::freetype::Error::CannotOpenResource
                && path_err != pbf_font_tools::freetype::Error::InvalidPath
            {
                return Err(path_err.into());
            }
            let data = FontData::open(path).map_err(|e| FontError::IoError(e, path.to_path_buf()))?;
            let face = memory_face(lib, &data, 0)?;
            info!(
                font.path = %path.display(),
                font.size = data.map.len(),
                "Opened font from a memory mapping instead of by path ({path_err})",
            );
            Ok((face, Some(data)))
        }
    }
}

/// Discovers fonts at `path` and registers them in `fonts`.
///
/// If `path` is
/// - a directory, we walked recursively, or
/// - if it is a single font file we register this
#[instrument(skip(lib, fonts), fields(path = ?path), err(Debug))]
fn discover_fonts(lib: &Library, path: PathBuf, fonts: &mut DashMap<String, FontSource>) -> Result<(), FontError> {
    if path.is_file() {
        if !path
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|e| FontFormat::VARIANTS.contains(&e))
        {
            return Err(FontError::InvalidFontFilePath(path));
        }
        return parse_font(lib, fonts, path);
    }

    let start_count = fonts.len();
    let font_files = walk_files(&path, FontFormat::VARIANTS).map_err(|e| FontError::IoError(e.into(), path.clone()))?;
    for font_path in font_files {
        parse_font(lib, fonts, font_path)?;
    }
    if fonts.len() == start_count {
        return Err(FontError::NoFontFilesFound(path));
    }
    Ok(())
}

/// Parses a font file and extracts all faces.
/// Font names are normalized (family + style, e.g., "Arial Bold").
#[instrument(skip(lib, fonts), fields(path = ?path), err(Debug))]
fn parse_font(lib: &Library, fonts: &mut DashMap<String, FontSource>, path: PathBuf) -> Result<(), FontError> {
    static RE_SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\s|/|,)+").expect("regex pattern is valid"));

    // The discovery filter only admits the lowercase extensions in
    // `FontFormat::VARIANTS`, so this parse succeeds for every file we reach.
    let format = path
        .extension()
        .and_then(OsStr::to_str)
        .and_then(|e| e.parse::<FontFormat>().ok());

    let (mut face, data) = open_first_face(lib, &path)?;
    let num_faces = face.num_faces() as isize;
    for face_index in 0..num_faces {
        if face_index > 0 {
            face = open_face(lib, &path, face_index, data.as_ref())?;
        }
        let Some(family) = face.family_name() else {
            return Err(FontError::MissingFamilyName(path));
        };
        let mut name = family.clone();
        let style = face.style_name();
        if let Some(style) = &style {
            name.push(' ');
            name.push_str(style);
        }
        // Make sure font name has no slashes or commas, replacing them with spaces and de-duplicating spaces
        name = RE_SPACES.replace_all(name.as_str(), " ").to_string();

        match fonts.entry(name) {
            Entry::Occupied(v) => {
                warn!(
                    font.name = %v.key(),
                    font.path.kept = %v.get().path.display(),
                    font.path.dropped = %path.display(),
                    "Ignoring duplicate font: already configured from another path"
                );
            }
            Entry::Vacant(v) => {
                let key = v.key();
                let Some((codepoints, glyphs, ranges, start, end)) = get_available_codepoints(&face) else {
                    warn!(
                        font.name = %key,
                        font.path = %path.display(),
                        "Ignoring font: no available glyphs"
                    );
                    continue;
                };

                info!(
                    font.name = %key,
                    font.path = %path.display(),
                    font.glyph_count = glyphs,
                    font.range.start = start,
                    font.range.end = end,
                    "Configured font"
                );
                debug!(
                    font.name = %key,
                    font.ranges = %ranges
                        .iter()
                        .map(|(s, e)| if s == e {
                            format!("{s:02X}")
                        } else {
                            format!("{s:02X}-{e:02X}")
                        })
                        .join(", "),
                    "Available font ranges"
                );

                let id = SourceId::intern(key);
                v.insert(FontSource {
                    id,
                    path: path.clone(),
                    data: data.clone(),
                    face_index,
                    codepoints: Arc::new(codepoints),
                    catalog_entry: CatalogFontEntry {
                        family,
                        style,
                        glyphs,
                        start,
                        end,
                        format,
                        // FIXME: stat the font file and surface its mtime.
                        last_modified_at: None,
                    },
                });
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::assert_matches;

    use super::*;

    fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join("tests")
            .join("fixtures")
            .join(name)
    }

    fn overpass_sources() -> FontSources {
        let mut sources = FontSources::default();
        sources.recursively_add_directory(fixture("fonts")).unwrap();
        sources
    }

    #[test]
    fn a_repeated_font_shares_the_key_of_one_mention_but_order_matters() {
        let sources = overpass_sources();
        let light_regular = sources
            .cache_key("Overpass Mono Light,Overpass Mono Regular", 0, 255)
            .unwrap();

        assert_eq!(
            sources
                .cache_key("Overpass Mono Light,Overpass Mono Regular,Overpass Mono Light", 0, 255)
                .unwrap(),
            light_regular
        );
        assert_ne!(
            sources
                .cache_key("Overpass Mono Regular,Overpass Mono Light", 0, 255)
                .unwrap(),
            light_regular
        );
    }

    #[test]
    fn an_unknown_font_fails_the_key_and_interns_nothing() {
        let sources = overpass_sources();
        let err = sources
            .cache_key("Overpass Mono Light,request-only-font", 0, 255)
            .unwrap_err();

        assert_matches!(err, FontError::FontNotFound(name) if name == "request-only-font");
        assert_eq!(SourceId::lookup("request-only-font"), None);
    }

    #[test]
    fn an_alias_serves_the_same_bytes_as_the_explicit_fontstack() {
        let sources = overpass_sources();
        sources
            .add_alias(
                "Overpass Mono".to_owned(),
                vec!["Overpass Mono Regular".to_owned(), "Overpass Mono Light".to_owned()],
            )
            .unwrap();

        assert_eq!(
            sources.cache_key("Overpass Mono", 0, 255).unwrap(),
            sources
                .cache_key("Overpass Mono Regular,Overpass Mono Light", 0, 255)
                .unwrap()
        );
        assert_eq!(
            sources.cache_key("Overpass Mono Light,Overpass Mono", 0, 255).unwrap(),
            sources
                .cache_key("Overpass Mono Light,Overpass Mono Regular", 0, 255)
                .unwrap(),
            "a font shared between the request and the alias appears once"
        );
        let aliased = sources.get_font_range("Overpass Mono", 0, 255).unwrap();
        let explicit = sources
            .get_font_range("Overpass Mono Regular,Overpass Mono Light", 0, 255)
            .unwrap();
        assert_eq!(aliased, explicit);
    }

    #[test]
    fn an_alias_may_shadow_a_font_and_include_it() {
        let sources = overpass_sources();
        sources
            .add_alias(
                "Overpass Mono Regular".to_owned(),
                vec!["Overpass Mono Regular".to_owned(), "Overpass Mono Light".to_owned()],
            )
            .unwrap();

        let shadowed = sources.get_font_range("Overpass Mono Regular", 0, 255).unwrap();
        // A fresh source set without the alias provides the explicit baseline.
        let explicit = overpass_sources()
            .get_font_range("Overpass Mono Regular,Overpass Mono Light", 0, 255)
            .unwrap();
        assert_eq!(shadowed, explicit);

        let catalog = sources.get_catalog();
        let entry = catalog
            .get("Overpass Mono Regular")
            .expect("the shadowed name stays cataloged");
        assert_eq!(entry.style, None, "the alias entry replaces the font's");
    }

    #[test]
    fn invalid_aliases_are_rejected() {
        let sources = overpass_sources();

        let err = sources
            .add_alias("has,comma".to_owned(), vec!["Overpass Mono Regular".to_owned()])
            .unwrap_err();
        assert_matches!(err, FontError::InvalidAliasName(_));

        let err = sources.add_alias("Empty".to_owned(), vec![]).unwrap_err();
        assert_matches!(err, FontError::EmptyAlias(_));

        let err = sources
            .add_alias("Unknown".to_owned(), vec!["Nonexistent".to_owned()])
            .unwrap_err();
        assert_matches!(err, FontError::AliasFontNotFound { .. });

        sources
            .add_alias("Stack".to_owned(), vec!["Overpass Mono Regular".to_owned()])
            .unwrap();
        let err = sources
            .add_alias("Nested".to_owned(), vec!["Stack".to_owned()])
            .unwrap_err();
        assert_matches!(err, FontError::AliasWithinAlias { .. });

        let too_many = vec!["Overpass Mono Regular".to_owned(); MAX_FONT_IDS_PER_REQUEST + 1];
        let err = sources.add_alias("Big".to_owned(), too_many).unwrap_err();
        assert_matches!(err, FontError::TooManyFontsInAlias { .. });
    }

    #[test]
    fn the_catalog_lists_aliases_with_merged_coverage() {
        let mut sources = overpass_sources();
        sources.recursively_add_directory(fixture("fonts2/u+3320.ttf")).unwrap();
        sources
            .add_alias(
                "My Stack".to_owned(),
                vec!["Overpass Mono Regular".to_owned(), "DummyTestFont Regular".to_owned()],
            )
            .unwrap();

        let catalog = sources.get_catalog();
        let entry = catalog.get("My Stack").expect("alias is cataloged");
        insta::assert_json_snapshot!(entry, @r#"
        {
          "family": "My Stack",
          "glyphs": 935,
          "start": 0,
          "end": 128276
        }
        "#);
    }

    #[test]
    fn duplicate_ids_are_deduplicated_before_rendering() {
        let mut sources = FontSources::default();
        sources
            .recursively_add_directory(
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../..")
                    .join("tests")
                    .join("fixtures")
                    .join("fonts")
                    .join("overpass-mono-regular.ttf"),
            )
            .unwrap();

        let single = sources.get_font_range("Overpass Mono Regular", 0, 255).unwrap();
        let repeated_ids = vec!["Overpass Mono Regular"; 50].join(",");
        let repeated = sources.get_font_range(&repeated_ids, 0, 255).unwrap();

        assert_eq!(single, repeated);
    }

    #[test]
    fn too_many_ids_are_rejected_before_any_work() {
        let sources = FontSources::default();

        let ids = (0..=MAX_FONT_IDS_PER_REQUEST)
            .map(|i| format!("nonexistent{i}"))
            .collect::<Vec<_>>()
            .join(",");

        let Err(err) = sources.get_font_range(&ids, 0, 255) else {
            panic!("expected TooManyFontIds, got Ok");
        };
        assert_matches!(err, FontError::TooManyFontIds { .. });
    }

    #[test]
    fn exactly_max_ids_is_not_rejected_by_the_count_check() {
        let sources = FontSources::default();

        let ids = (0..MAX_FONT_IDS_PER_REQUEST)
            .map(|i| format!("nonexistent{i}"))
            .collect::<Vec<_>>()
            .join(",");

        let Err(err) = sources.get_font_range(&ids, 0, 255) else {
            panic!("expected FontNotFound, got Ok");
        };
        assert_matches!(err, FontError::FontNotFound(_));
    }

    #[cfg(unix)]
    #[test]
    fn k8s_configmap_symlinks_do_not_warn_about_duplicates() {
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        let real_dir = root.join("..2024_05_17_17_57_51.390489675");
        std::fs::create_dir_all(&real_dir).unwrap();
        let font_src = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join("tests")
            .join("fixtures")
            .join("fonts2/u+3320.ttf");
        std::fs::copy(&font_src, real_dir.join("u3320.ttf")).unwrap();
        symlink("..2024_05_17_17_57_51.390489675", root.join("..data")).unwrap();
        symlink("..data/u3320.ttf", root.join("u3320.ttf")).unwrap();

        let mut sources = FontSources::default();
        sources.recursively_add_directory(root.to_path_buf()).unwrap();
        assert_eq!(
            sources.get_catalog().len(),
            1,
            "expected exactly one font, not duplicates from the ..data/..timestamped tree"
        );
    }

    #[test]
    fn faces_can_be_opened_from_a_memory_mapping() {
        let lib = Library::init().unwrap();
        let font_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join("tests")
            .join("fixtures")
            .join("fonts2")
            .join("u+3320.ttf");
        let data = FontData::open(&font_path).unwrap();

        let face = open_face(&lib, &font_path, 0, Some(&data)).unwrap();
        assert_eq!(face.family_name().as_deref(), Some("DummyTestFont"));
    }

    #[test]
    fn fonts_with_non_ascii_paths_are_discovered_and_rendered() {
        // On Windows, FreeType reads the path as ANSI instead of UTF-8, so such a font can only be
        // served if Martin reads the file itself. Other platforms open the path directly and this
        // test still guards the behaviour end to end.
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path().join("字体目录");
        std::fs::create_dir_all(&dir).unwrap();
        let font_src = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join("tests")
            .join("fixtures")
            .join("fonts2")
            .join("u+3320.ttf");
        std::fs::copy(&font_src, dir.join("测试字体.ttf")).unwrap();

        let mut sources = FontSources::default();
        sources.recursively_add_directory(dir).unwrap();
        assert_eq!(
            sources.get_catalog().len(),
            1,
            "font in a non-ASCII directory must be discovered"
        );

        let glyphs = sources.get_font_range("DummyTestFont Regular", 0x3300, 0x33ff).unwrap();
        assert!(!glyphs.is_empty(), "expected the glyph range to be served");
    }

    #[test]
    fn catalog_reports_font_format_from_extension() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join("tests")
            .join("fixtures")
            .join("fonts");
        let mut sources = FontSources::default();
        sources.recursively_add_directory(dir).unwrap();

        let formats: Vec<FontFormat> = sources.get_catalog().values().filter_map(|e| e.format).collect();
        assert!(
            formats.contains(&FontFormat::Ttf),
            "expected the .ttf fixture to report Ttf, got {formats:?}"
        );
        assert!(
            formats.contains(&FontFormat::Otf),
            "expected the .otf fixture to report Otf, got {formats:?}"
        );
    }

    #[test]
    fn available_codepoints() {
        let lib = Library::init().unwrap();

        // U+3320: SQUARE SANTIIMU, U+1F60A: SMILING FACE WITH SMILING EYES
        for codepoint in [0x3320, 0x1f60a] {
            let font_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join(format!("../../tests/fixtures/fonts2/u+{codepoint:x}.ttf"));
            assert!(font_path.is_file(), "{}", font_path.display());
            // Go through the same helper as production code: on Windows the checkout path itself
            // may be non-ASCII, in which case a plain `new_face` cannot open the fixture either.
            let (face, _data) = open_first_face(&lib, &font_path).unwrap();

            let (_codepoints, count, _ranges, first, last) = get_available_codepoints(&face).unwrap();
            assert_eq!(count, 2);
            assert_eq!(format!("U+{first:X}"), format!("U+{codepoint:X}"));
            assert_eq!(format!("U+{last:X}"), format!("U+{codepoint:X}"));
        }
    }
}
