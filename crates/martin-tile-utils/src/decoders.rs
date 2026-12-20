use flate2::bufread::{MultiGzDecoder, ZlibDecoder};
use flate2::read::{GzEncoder, ZlibEncoder};

/// The decoded size the gzip trailer records, capped at 64 times the compressed size.
fn gzip_size_hint(data: &[u8]) -> usize {
    data.last_chunk::<4>()
        .map_or(0, |trailer| u32::from_le_bytes(*trailer) as usize)
        .min(data.len().saturating_mul(64))
}

/// Reads `reader` to the end into a buffer without spare capacity.
fn read_all(mut reader: impl std::io::Read, capacity: usize) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(capacity);
    reader.read_to_end(&mut out)?;
    out.shrink_to_fit();
    Ok(out)
}

pub fn decode_gzip(data: &[u8]) -> Result<Vec<u8>, std::io::Error> {
    let decoder = hotpath::io!(MultiGzDecoder::new(data), label = { "decode_gzip" });
    read_all(decoder, gzip_size_hint(data))
}

/// Compresses `data` with `encoding`; data that is uncompressed or internally compressed stays as is.
pub fn encode(data: Vec<u8>, encoding: crate::Encoding) -> Result<Vec<u8>, std::io::Error> {
    use crate::Encoding;
    match encoding {
        Encoding::Uncompressed | Encoding::Internal => Ok(data),
        Encoding::Gzip => encode_gzip(&data),
        Encoding::Zlib => encode_zlib(&data),
        Encoding::Brotli => encode_brotli(&data),
        Encoding::Zstd => encode_zstd(&data),
    }
}

pub fn encode_zlib(data: &[u8]) -> Result<Vec<u8>, std::io::Error> {
    let encoder = hotpath::io!(
        ZlibEncoder::new(data, flate2::Compression::default()),
        label = { "encode_zlib" }
    );
    read_all(encoder, 0)
}

pub fn decode_zlib(data: &[u8]) -> Result<Vec<u8>, std::io::Error> {
    let decoder = hotpath::io!(ZlibDecoder::new(data), label = { "decode_zlib" });
    read_all(decoder, 0)
}

pub fn encode_gzip(data: &[u8]) -> Result<Vec<u8>, std::io::Error> {
    let encoder = hotpath::io!(
        GzEncoder::new(data, flate2::Compression::default()),
        label = { "encode_gzip" }
    );
    read_all(encoder, 0)
}

pub fn decode_brotli(data: &[u8]) -> Result<Vec<u8>, std::io::Error> {
    let decoder = hotpath::io!(brotli::Decompressor::new(data, 4096), label = { "decode_brotli" });
    read_all(decoder, 0)
}

pub fn encode_brotli(data: &[u8]) -> Result<Vec<u8>, std::io::Error> {
    let encoder = hotpath::io!(
        brotli::CompressorReader::new(data, 4096, 11, 22),
        label = { "encode_brotli" }
    );
    read_all(encoder, 0)
}

/// Compresses `data` with brotli at quality 6.
///
/// Uses the C encoder, because brotli-rs zero-fills a 2 MiB hash table on every call.
#[hotpath::measure]
pub fn encode_brotli_q6(data: &[u8]) -> Result<Vec<u8>, std::io::Error> {
    use std::io::Write as _;

    use brotlic::{BrotliEncoderOptions, CompressorWriter, Quality};
    let encoder = BrotliEncoderOptions::new()
        .quality(Quality::new(6).map_err(std::io::Error::other)?)
        .size_hint(u32::try_from(data.len()).unwrap_or(u32::MAX))
        .build()
        .map_err(std::io::Error::other)?;
    let mut writer = CompressorWriter::with_encoder(encoder, Vec::new());
    writer.write_all(data)?;
    let mut out = writer.into_inner()?;
    out.shrink_to_fit();
    Ok(out)
}

pub fn decode_zstd(data: &[u8]) -> Result<Vec<u8>, std::io::Error> {
    let decoder = hotpath::io!(zstd::Decoder::with_buffer(data)?, label = { "decode_zstd" });
    read_all(decoder, 0)
}

#[hotpath::measure]
pub fn encode_zstd(data: &[u8]) -> Result<Vec<u8>, std::io::Error> {
    // `bulk::compress` allocates the worst-case compressed size and returns it unshrunk.
    let mut out = zstd::bulk::compress(data, 0)?;
    out.shrink_to_fit();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;
    use crate::Encoding;

    type Decode = fn(&[u8]) -> std::io::Result<Vec<u8>>;

    const DATA: &[u8] = b"tile bytes tile bytes tile bytes";

    #[rstest]
    #[case::gzip(Encoding::Gzip, decode_gzip)]
    #[case::zlib(Encoding::Zlib, decode_zlib)]
    #[case::brotli(Encoding::Brotli, decode_brotli)]
    #[case::zstd(Encoding::Zstd, decode_zstd)]
    fn encode_round_trips(#[case] encoding: Encoding, #[case] decode: Decode) {
        let encoded = encode(DATA.to_vec(), encoding).unwrap();
        assert_ne!(encoded, DATA);
        assert_eq!(decode(&encoded).unwrap(), DATA);
    }

    #[rstest]
    #[case::empty(b"")]
    #[case::tile(DATA)]
    fn encode_brotli_q6_round_trips(#[case] data: &[u8]) {
        assert_eq!(decode_brotli(&encode_brotli_q6(data).unwrap()).unwrap(), data);
    }

    #[rstest]
    #[case::gzip(encode_gzip)]
    #[case::zlib(encode_zlib)]
    #[case::brotli(encode_brotli)]
    #[case::brotli_q6(encode_brotli_q6)]
    #[case::zstd(encode_zstd)]
    fn encoded_output_has_no_spare_capacity(#[case] encode: fn(&[u8]) -> std::io::Result<Vec<u8>>) {
        let encoded = encode(&vec![7; 64 * 1024]).unwrap();
        assert_eq!(encoded.capacity(), encoded.len());
    }

    #[rstest]
    #[case::uncompressed(Encoding::Uncompressed)]
    #[case::internal(Encoding::Internal)]
    fn encode_passes_through(#[case] encoding: Encoding) {
        assert_eq!(encode(DATA.to_vec(), encoding).unwrap(), DATA);
    }
}
