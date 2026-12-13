use crate::{AssetError, MAX_PNG_INPUT_BYTES, RasterImage};
use std::{
    collections::BTreeSet,
    io::{Cursor, Read},
    ops::Range,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedRasterImage {
    pub width: u32,
    pub height: u32,
    /// One original PNG index per real pixel, in row-major order without packed padding.
    pub indices: Vec<u8>,
    /// Straight sRGB RGBA8 entries preserve declaration order, duplicates and hidden RGB.
    pub palette: Vec<[u8; 4]>,
    /// Override bindings can check palette coverage without rescanning the native indices.
    pub max_index: u8,
}

#[derive(Debug, Clone)]
pub struct PngLimits {
    pub max_input_bytes: usize,
    pub max_pixels: u64,
    pub max_output_bytes: usize,
    pub max_metadata_bytes: usize,
    pub max_decoder_bytes: usize,
    pub max_allocation_bytes: usize,
}

impl Default for PngLimits {
    fn default() -> Self {
        Self {
            max_input_bytes: MAX_PNG_INPUT_BYTES,
            max_pixels: 16_777_216,
            max_output_bytes: 64 * 1_048_576,
            max_metadata_bytes: 1_048_576,
            max_decoder_bytes: 64 * 1_048_576,
            max_allocation_bytes: 192 * 1_048_576,
        }
    }
}

struct Header {
    width: u32,
    height: u32,
    depth: u8,
    color: u8,
    interlaced: bool,
    rgba_len: usize,
    idat_bytes: u64,
    palette: Option<Range<usize>>,
    transparency: Option<Range<usize>>,
}

fn invalid(message: impl Into<String>) -> AssetError {
    AssetError::Invalid(message.into())
}
fn limit(message: &str) -> AssetError {
    AssetError::Limit(message.into())
}
fn unsupported(message: &str) -> AssetError {
    AssetError::Unsupported(message.into())
}
fn integer(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes.try_into().expect("checked PNG integer length"))
}

fn preflight(data: &[u8], limits: &PngLimits) -> Result<Header, AssetError> {
    // Cover bounded inflate-validator scratch before any decompressor is constructed.
    if limits.max_decoder_bytes < 128 * 1024 {
        return Err(limit(
            "PNG decoder budget must cover at least 128 KiB scratch",
        ));
    }
    if data.len() > limits.max_input_bytes {
        return Err(limit("PNG input byte budget exceeded"));
    }
    if !data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(invalid("PNG signature missing"));
    }
    let mut offset = 8_usize;
    let (mut header, mut seen_data, mut ended_data, mut ended) = (None, false, false, false);
    let mut metadata = 0_usize;
    let mut unique = BTreeSet::new();
    let mut chunks = 0_usize;
    let mut idat_bytes = 0_u64;
    while offset < data.len() {
        chunks += 1;
        if chunks > 65_536 {
            return Err(limit("PNG chunk-count budget exceeded"));
        }
        let prefix = data
            .get(
                offset
                    ..offset
                        .checked_add(8)
                        .ok_or_else(|| invalid("chunk offset overflow"))?,
            )
            .ok_or_else(|| invalid("truncated PNG chunk header"))?;
        let length =
            usize::try_from(integer(&prefix[..4])).map_err(|_| limit("chunk size overflow"))?;
        let end = offset
            .checked_add(12)
            .and_then(|v| v.checked_add(length))
            .ok_or_else(|| invalid("PNG chunk length overflow"))?;
        if end > data.len() {
            return Err(invalid("truncated PNG chunk payload/CRC"));
        }
        let kind: [u8; 4] = prefix[4..8].try_into().expect("checked chunk name length");
        if !kind.iter().all(u8::is_ascii_alphabetic) || !kind[2].is_ascii_uppercase() {
            return Err(invalid("invalid PNG chunk type/reserved bit"));
        }
        let payload = &data[offset + 8..end - 4];
        if crc32fast::hash(&data[offset + 4..end - 4]) != integer(&data[end - 4..end]) {
            return Err(invalid("PNG chunk CRC mismatch"));
        }
        if header.is_none() && kind != *b"IHDR" {
            return Err(invalid("IHDR must be the first chunk"));
        }
        if kind != *b"IDAT" {
            metadata = metadata
                .checked_add(length + 12)
                .ok_or_else(|| limit("metadata size overflow"))?;
            if metadata > limits.max_metadata_bytes {
                return Err(limit("PNG metadata byte budget exceeded"));
            }
            if seen_data {
                ended_data = true;
            }
        }
        match &kind {
            b"IHDR" => {
                if header.is_some() || payload.len() != 13 {
                    return Err(invalid("invalid/duplicate IHDR"));
                }
                let (width, height, depth, color) = (
                    integer(&payload[..4]),
                    integer(&payload[4..8]),
                    payload[8],
                    payload[9],
                );
                let pixels = u64::from(width) * u64::from(height);
                if width == 0 || height == 0 || pixels > limits.max_pixels {
                    return Err(limit(
                        "positive PNG dimensions within pixel budget required",
                    ));
                }
                if depth == 16 {
                    return Err(unsupported("16-bit PNG is not quantized implicitly"));
                }
                if !matches!((color, depth), (0 | 3, 1 | 2 | 4 | 8) | (2 | 4 | 6, 8)) {
                    return Err(unsupported("PNG color type/bit depth"));
                }
                if payload[10] != 0 || payload[11] != 0 || payload[12] > 1 {
                    return Err(invalid(
                        "unsupported PNG compression/filter/interlace method",
                    ));
                }
                let rgba_len = usize::try_from(
                    pixels
                        .checked_mul(4)
                        .ok_or_else(|| limit("output size overflow"))?,
                )
                .map_err(|_| limit("output exceeds address space"))?;
                if rgba_len > limits.max_output_bytes {
                    return Err(limit("PNG RGBA output byte budget exceeded"));
                }
                // Reserve a worst-case decoder buffer plus both expanded and final RGBA buffers.
                let modeled = rgba_len
                    .checked_mul(2)
                    .and_then(|n| n.checked_add(limits.max_decoder_bytes))
                    .ok_or_else(|| limit("allocation size overflow"))?;
                if modeled > limits.max_allocation_bytes {
                    return Err(limit("PNG modeled allocation budget exceeded"));
                }
                header = Some(Header {
                    width,
                    height,
                    depth,
                    color,
                    interlaced: payload[12] == 1,
                    rgba_len,
                    idat_bytes: 0,
                    palette: None,
                    transparency: None,
                });
            }
            b"IDAT" => {
                if ended_data {
                    return Err(invalid("nonconsecutive IDAT chunks"));
                }
                seen_data = true;
                idat_bytes = idat_bytes
                    .checked_add(length as u64)
                    .ok_or_else(|| limit("IDAT size overflow"))?;
            }
            b"IEND" => {
                if !seen_data || !payload.is_empty() || end != data.len() {
                    return Err(invalid("invalid IEND or trailing PNG bytes"));
                }
                ended = true;
            }
            b"acTL" | b"fcTL" | b"fdAT" => {
                return Err(unsupported("animated PNG/APNG is not a static image asset"));
            }
            b"iCCP" | b"cICP" | b"mDCV" | b"cLLI" | b"eXIf" => {
                return Err(unsupported(
                    "ICC/HDR/CICP/EXIF color metadata requires explicit color management",
                ));
            }
            b"zTXt" | b"iTXt" => {
                return Err(unsupported(
                    "compressed/international PNG text metadata is outside the static image subset",
                ));
            }
            b"sRGB" | b"gAMA" | b"cHRM" => {
                if seen_data || !unique.insert(kind) {
                    return Err(invalid("late/duplicate PNG color metadata"));
                }
                match &kind {
                    b"sRGB" if payload.len() == 1 && payload[0] <= 3 => (),
                    b"gAMA" if payload.len() == 4 && integer(payload) == 45455 => (),
                    b"cHRM"
                        if payload.len() == 32
                            && payload
                                .chunks_exact(4)
                                .map(integer)
                                .eq([31270, 32900, 64000, 33000, 30000, 60000, 15000, 6000]) => {}
                    _ => {
                        return Err(unsupported(
                            "PNG color metadata does not declare supported sRGB encoding",
                        ));
                    }
                }
            }
            b"PLTE" | b"tRNS" => {
                if seen_data || !unique.insert(kind) {
                    return Err(invalid("late/duplicate PNG palette/transparency"));
                }
                // Reject incomplete RGB entries before the decoder builds its expanded palette.
                if kind == *b"PLTE"
                    && (!(3..=768).contains(&payload.len()) || !payload.len().is_multiple_of(3))
                {
                    return Err(invalid(
                        "PNG palette must contain 1..=256 complete RGB entries",
                    ));
                }
                let header = header.as_mut().expect("IHDR precedes PNG chunks");
                if kind == *b"PLTE" {
                    header.palette = Some(offset + 8..end - 4);
                } else {
                    header.transparency = Some(offset + 8..end - 4);
                }
            }
            b"sBIT" | b"pHYs" | b"tIME" | b"tEXt" | b"bKGD" | b"hIST" => (),
            _ => {
                return Err(unsupported(
                    "unknown PNG chunk is outside the supported static sRGB subset",
                ));
            }
        }
        offset = end;
    }
    if !ended {
        return Err(invalid("PNG IEND missing"));
    }
    let mut header = header.ok_or_else(|| invalid("PNG header missing"))?;
    header.idat_bytes = idat_bytes;
    Ok(header)
}

struct IdatReader<'a> {
    data: &'a [u8],
    offset: usize,
    remaining: &'a [u8],
}
impl Read for IdatReader<'_> {
    fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }
        // Chunk framing/length/CRC was checked in full before this zero-copy IDAT stream is made.
        while self.remaining.is_empty() && self.offset < self.data.len() {
            let length = integer(&self.data[self.offset..self.offset + 4]) as usize;
            let start = self.offset + 8;
            self.offset += length + 12;
            if &self.data[start - 4..start] == b"IDAT" {
                self.remaining = &self.data[start..start + length];
            }
        }
        let count = output.len().min(self.remaining.len());
        output[..count].copy_from_slice(&self.remaining[..count]);
        self.remaining = &self.remaining[count..];
        Ok(count)
    }
}

fn check_inflated_size(data: &[u8], header: &Header) -> Result<(), AssetError> {
    let channels = match header.color {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => unreachable!(),
    };
    let passes: &[(u32, u32, u32, u32)] = if header.interlaced {
        &[
            (0, 0, 8, 8),
            (4, 0, 8, 8),
            (0, 4, 4, 8),
            (2, 0, 4, 4),
            (0, 2, 2, 4),
            (1, 0, 2, 2),
            (0, 1, 1, 2),
        ]
    } else {
        &[(0, 0, 1, 1)]
    };
    let mut expected = 0_u64;
    for &(x, y, dx, dy) in passes {
        let width = header.width.saturating_sub(x).div_ceil(dx);
        let height = header.height.saturating_sub(y).div_ceil(dy);
        if width > 0 && height > 0 {
            let row = (u64::from(width) * channels * u64::from(header.depth)).div_ceil(8) + 1;
            expected = expected
                .checked_add(row * u64::from(height))
                .ok_or_else(|| limit("inflated byte count overflow"))?;
        }
    }
    // Bound decompression work even when a tiny IHDR accompanies a huge deflate stream.
    let input = IdatReader {
        data,
        offset: 8,
        remaining: &[],
    };
    let mut decoder = flate2::read::ZlibDecoder::new(input).take(expected + 1);
    let mut buffer = [0_u8; 16_384];
    let mut count = 0_u64;
    loop {
        let read = decoder
            .read(&mut buffer)
            .map_err(|error| invalid(format!("PNG deflate stream: {error}")))?;
        if read == 0 {
            break;
        }
        count += read as u64;
        if count > expected {
            return Err(limit("PNG expands beyond its declared scanline budget"));
        }
    }
    if count != expected {
        return Err(invalid("PNG inflated scanline data is truncated"));
    }
    // Reject concatenated/trailing compressed data even if the first zlib stream fills the image.
    if decoder.get_ref().total_in() != header.idat_bytes {
        return Err(invalid("PNG IDAT contains unused compressed bytes"));
    }
    Ok(())
}

pub fn decode_indexed_png(
    data: &[u8],
    limits: &PngLimits,
) -> Result<IndexedRasterImage, AssetError> {
    let header = preflight(data, limits)?;
    if header.color != 3 {
        return Err(unsupported("indexed PNG content requires color type 3"));
    }
    // Validate palette cardinality in raw checked chunks before constructing any decoder.
    let palette_range = header
        .palette
        .as_ref()
        .ok_or_else(|| invalid("indexed PNG palette missing"))?;
    let raw_palette = &data[palette_range.clone()];
    let entry_count = raw_palette.len() / 3;
    if entry_count > 1_usize << header.depth {
        return Err(invalid("indexed PNG palette exceeds its bit-depth range"));
    }
    let transparency = match header.transparency.as_ref() {
        Some(range) => {
            if range.start < palette_range.end || range.len() > entry_count {
                return Err(invalid(
                    "indexed PNG transparency must follow and fit its palette",
                ));
            }
            &data[range.clone()]
        }
        None => &[],
    };
    let palette_bytes = entry_count
        .checked_mul(4)
        .ok_or_else(|| limit("indexed PNG palette allocation overflow"))?;
    // Retain the old conservative two-RGBA-plane decoder model and charge our retained palette.
    let modeled = header
        .rgba_len
        .checked_mul(2)
        .and_then(|bytes| bytes.checked_add(limits.max_decoder_bytes))
        .and_then(|bytes| bytes.checked_add(palette_bytes))
        .ok_or_else(|| limit("indexed PNG allocation size overflow"))?;
    if modeled > limits.max_allocation_bytes {
        return Err(limit("indexed PNG modeled allocation budget exceeded"));
    }
    let row_bytes =
        usize::try_from((u64::from(header.width) * u64::from(header.depth)).div_ceil(8))
            .map_err(|_| limit("indexed PNG packed row size overflow"))?;
    let packed_bytes = row_bytes
        .checked_mul(header.height as usize)
        .ok_or_else(|| limit("indexed PNG packed output size overflow"))?;
    let pixels = header.rgba_len / 4;
    let owned_bytes = packed_bytes
        .checked_add(pixels)
        .and_then(|bytes| bytes.checked_add(palette_bytes))
        .and_then(|bytes| bytes.checked_add(limits.max_decoder_bytes))
        .ok_or_else(|| limit("indexed PNG owned allocation overflow"))?;
    if packed_bytes > limits.max_output_bytes || owned_bytes > limits.max_allocation_bytes {
        return Err(limit(
            "indexed PNG packed/unpacked allocation budget exceeded",
        ));
    }
    check_inflated_size(data, &header)?;
    let mut decoder = png::Decoder::new_with_limits(
        Cursor::new(data),
        png::Limits {
            bytes: limits.max_decoder_bytes,
        },
    );
    decoder.set_transformations(png::Transformations::IDENTITY);
    decoder.set_ignore_text_chunk(true);
    decoder.ignore_checksums(false);
    let mut reader = decoder
        .read_info()
        .map_err(|error| invalid(format!("indexed PNG metadata: {error}")))?;
    let needed = reader
        .output_buffer_size()
        .ok_or_else(|| limit("indexed PNG decoded buffer size overflow"))?;
    if needed != packed_bytes {
        return Err(invalid(
            "indexed PNG packed buffer does not match dimensions",
        ));
    }
    let mut decoded = Vec::new();
    decoded
        .try_reserve_exact(packed_bytes)
        .map_err(|_| AssetError::Allocation)?;
    // The decoder ORs sub-byte Adam7 pixels into the destination; initialization is required.
    decoded.resize(packed_bytes, 0);
    let info = reader
        .next_frame(&mut decoded)
        .map_err(|error| invalid(format!("indexed PNG pixels: {error}")))?;
    reader
        .finish()
        .map_err(|error| invalid(format!("indexed PNG finalization: {error}")))?;
    if info.width != header.width
        || info.height != header.height
        || info.color_type != png::ColorType::Indexed
        || info.bit_depth as u8 != header.depth
        || info.line_size != row_bytes
        || info.buffer_size() != packed_bytes
    {
        return Err(invalid("indexed PNG decoded layout changed"));
    }
    drop(reader);
    let mut palette = Vec::new();
    palette
        .try_reserve_exact(entry_count)
        .map_err(|_| AssetError::Allocation)?;
    // Eight-bit decoder output is already one byte per pixel; validate and reuse it.
    // Sub-byte rows still need a separate unpacked plane, including interlaced input.
    let mut indices = Vec::new();
    if header.depth != 8 {
        indices
            .try_reserve_exact(pixels)
            .map_err(|_| AssetError::Allocation)?;
    }
    let retained_capacity = decoded
        .capacity()
        .checked_add(indices.capacity())
        .and_then(|bytes| {
            palette
                .capacity()
                .checked_mul(4)
                .and_then(|palette| bytes.checked_add(palette))
        })
        .and_then(|bytes| bytes.checked_add(limits.max_decoder_bytes))
        .ok_or_else(|| limit("indexed PNG capacity size overflow"))?;
    if retained_capacity > limits.max_allocation_bytes {
        return Err(limit("indexed PNG retained capacity budget exceeded"));
    }
    let mut max_index = 0;
    let depth = usize::from(header.depth);
    let mask = ((1_u16 << depth) - 1) as u8;
    if depth == 8 {
        for &index in &decoded {
            if usize::from(index) >= entry_count {
                return Err(invalid(
                    "indexed PNG pixel references a missing palette entry",
                ));
            }
            max_index = max_index.max(index);
        }
        indices = decoded;
    } else {
        for row in decoded.chunks_exact(row_bytes) {
            for x in 0..header.width as usize {
                let bit = x * depth;
                let index = (row[bit / 8] >> (8 - depth - bit % 8)) & mask;
                // Padding bits are never pixels and must not participate in range checks or max_index.
                if usize::from(index) >= entry_count {
                    return Err(invalid(
                        "indexed PNG pixel references a missing palette entry",
                    ));
                }
                max_index = max_index.max(index);
                indices.push(index);
            }
        }
    }
    for (index, rgb) in raw_palette.chunks_exact(3).enumerate() {
        palette.push([
            rgb[0],
            rgb[1],
            rgb[2],
            transparency.get(index).copied().unwrap_or(255),
        ]);
    }
    Ok(IndexedRasterImage {
        width: header.width,
        height: header.height,
        indices,
        palette,
        max_index,
    })
}

pub fn rasterize_png(data: &[u8], limits: &PngLimits) -> Result<RasterImage, AssetError> {
    rasterize_png_inner(data, limits, false)
}

/// Decode PNG channel bytes as data, retaining RGB even when alpha is zero.
pub fn rasterize_png_data(data: &[u8], limits: &PngLimits) -> Result<RasterImage, AssetError> {
    rasterize_png_inner(data, limits, true)
}

fn rasterize_png_inner(
    data: &[u8],
    limits: &PngLimits,
    preserve_hidden_rgb: bool,
) -> Result<RasterImage, AssetError> {
    let header = preflight(data, limits)?;
    check_inflated_size(data, &header)?;
    let mut decoder = png::Decoder::new_with_limits(
        Cursor::new(data),
        png::Limits {
            bytes: limits.max_decoder_bytes,
        },
    );
    decoder.set_transformations(png::Transformations::EXPAND);
    decoder.set_ignore_text_chunk(true);
    decoder.ignore_checksums(false);
    let mut reader = decoder
        .read_info()
        .map_err(|error| invalid(format!("PNG metadata: {error}")))?;
    if reader.info().animation_control.is_some() || reader.info().frame_control.is_some() {
        return Err(unsupported("APNG"));
    }
    let needed = reader
        .output_buffer_size()
        .ok_or_else(|| limit("PNG expanded buffer size overflow"))?;
    if needed > header.rgba_len || needed > limits.max_output_bytes {
        return Err(limit("PNG expanded output byte budget exceeded"));
    }
    let mut decoded = Vec::new();
    decoded
        .try_reserve_exact(needed)
        .map_err(|_| AssetError::Allocation)?;
    decoded.resize(needed, 0);
    let info = reader
        .next_frame(&mut decoded)
        .map_err(|error| invalid(format!("PNG pixels: {error}")))?;
    reader
        .finish()
        .map_err(|error| invalid(format!("PNG finalization: {error}")))?;
    if info.width != header.width
        || info.height != header.height
        || info.bit_depth != png::BitDepth::Eight
    {
        return Err(invalid("PNG decoded dimensions/depth changed"));
    }
    let channels = match info.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        _ => return Err(invalid("indexed PNG failed palette expansion")),
    };
    let expected = header.rgba_len / 4 * channels;
    if info.buffer_size() != expected || decoded.len() < expected {
        return Err(invalid("PNG output buffer does not match dimensions"));
    }
    // Release decoder state before allocating or returning the normalized image.
    drop(reader);
    if info.color_type == png::ColorType::Rgba {
        // Reuse the decoded RGBA plane; only fully transparent hidden RGB is erased.
        for pixel in decoded.chunks_exact_mut(4) {
            if !preserve_hidden_rgb && pixel[3] == 0 {
                pixel[..3].fill(0);
            }
        }
        return Ok(RasterImage {
            width: header.width,
            height: header.height,
            rgba: decoded,
        });
    }
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(header.rgba_len)
        .map_err(|_| AssetError::Allocation)?;
    for pixel in decoded[..info.buffer_size()].chunks_exact(channels) {
        let value = match info.color_type {
            png::ColorType::Grayscale => [pixel[0], pixel[0], pixel[0], 255],
            png::ColorType::GrayscaleAlpha => [pixel[0], pixel[0], pixel[0], pixel[1]],
            png::ColorType::Rgb => [pixel[0], pixel[1], pixel[2], 255],
            png::ColorType::Rgba => [pixel[0], pixel[1], pixel[2], pixel[3]],
            _ => unreachable!(),
        };
        // Keep straight encoded channels intact at partial alpha; erase hidden RGB only at alpha zero.
        rgba.extend_from_slice(if !preserve_hidden_rgb && value[3] == 0 {
            &[0, 0, 0, 0]
        } else {
            &value
        });
    }
    Ok(RasterImage {
        width: header.width,
        height: header.height,
        rgba,
    })
}
