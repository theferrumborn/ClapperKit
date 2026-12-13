use rve_graphics::{AssetError, PngLimits, rasterize_png};
use std::io::Write;

fn encode(
    color: png::ColorType,
    depth: png::BitDepth,
    pixels: &[u8],
    palette: Option<&[u8]>,
    trns: Option<&[u8]>,
) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, 2, 1);
        encoder.set_color(color);
        encoder.set_depth(depth);
        if let Some(palette) = palette {
            encoder.set_palette(palette);
        }
        if let Some(trns) = trns {
            encoder.set_trns(trns);
        }
        encoder
            .write_header()
            .unwrap()
            .write_image_data(pixels)
            .unwrap();
    }
    bytes
}

fn chunk(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    // Original fixtures use the same published PNG framing and independent CRC verification.
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    bytes.extend_from_slice(kind);
    bytes.extend_from_slice(payload);
    bytes.extend_from_slice(&crc32fast::hash(&bytes[4..]).to_be_bytes());
    bytes
}

fn insert(bytes: &[u8], kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut result = bytes[..33].to_vec();
    result.extend_from_slice(&chunk(kind, payload));
    result.extend_from_slice(&bytes[33..]);
    result
}

fn raw_png(width: u32, height: u32, interlaced: bool, raw: &[u8]) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::new();
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, u8::from(interlaced)]);
    bytes.extend_from_slice(&chunk(b"IHDR", &header));
    let mut compressor =
        flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    compressor.write_all(raw).unwrap();
    bytes.extend_from_slice(&chunk(b"IDAT", &compressor.finish().unwrap()));
    bytes.extend_from_slice(&chunk(b"IEND", &[]));
    bytes
}

fn raw_indexed_png(palette: &[u8], trns: Option<&[u8]>) -> Vec<u8> {
    // Build chunk framing directly so the encoder cannot normalize an invalid palette length.
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::new();
    header.extend_from_slice(&1_u32.to_be_bytes());
    header.extend_from_slice(&1_u32.to_be_bytes());
    header.extend_from_slice(&[8, 3, 0, 0, 0]);
    bytes.extend_from_slice(&chunk(b"IHDR", &header));
    bytes.extend_from_slice(&chunk(b"PLTE", palette));
    if let Some(trns) = trns {
        bytes.extend_from_slice(&chunk(b"tRNS", trns));
    }
    // Every case has a valid one-pixel scanline and zlib checksum; only PLTE length varies.
    let mut compressor =
        flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    compressor.write_all(&[0, 0]).unwrap();
    bytes.extend_from_slice(&chunk(b"IDAT", &compressor.finish().unwrap()));
    bytes.extend_from_slice(&chunk(b"IEND", &[]));
    bytes
}

#[test]
fn rejects_malformed_palette_lengths_without_panicking() {
    for length in [0, 1, 2, 4, 5, 767, 769, 771] {
        let palette = vec![200; length];
        for trns in [None, Some(&[128][..])] {
            // Four/five-byte palettes previously reached a bounds panic in RGB/RGBA expansion.
            assert!(
                matches!(
                    rasterize_png(&raw_indexed_png(&palette, trns), &PngLimits::default()),
                    Err(AssetError::Invalid(_))
                ),
                "PLTE length {length}, tRNS present: {}",
                trns.is_some()
            );
        }
    }
}

#[test]
fn decodes_complete_palette_entries_through_the_size_boundary() {
    for entries in [1, 2, 255, 256] {
        let palette = [200, 100, 50].repeat(entries);
        for trns in [None, Some(&[128][..])] {
            let image =
                rasterize_png(&raw_indexed_png(&palette, trns), &PngLimits::default()).unwrap();
            assert_eq!((image.width, image.height), (1, 1));
            assert_eq!(
                image.rgba,
                [200, 100, 50, if trns.is_some() { 128 } else { 255 }]
            );
        }
    }
}

#[test]
fn decodes_rgb_rgba_gray_gray_alpha_and_hidden_rgb_contract() {
    let cases = [
        (
            png::ColorType::Rgb,
            vec![10, 20, 30, 40, 50, 60],
            vec![10, 20, 30, 255, 40, 50, 60, 255],
        ),
        (
            png::ColorType::Rgba,
            vec![200, 100, 50, 128, 100, 200, 50, 0],
            vec![200, 100, 50, 128, 0, 0, 0, 0],
        ),
        (
            png::ColorType::Rgba,
            vec![255, 3, 4, 0, 7, 8, 9, 0],
            vec![0; 8],
        ),
        (
            png::ColorType::Grayscale,
            vec![10, 200],
            vec![10, 10, 10, 255, 200, 200, 200, 255],
        ),
        (
            png::ColorType::GrayscaleAlpha,
            vec![80, 128, 200, 0],
            vec![80, 80, 80, 128, 0, 0, 0, 0],
        ),
    ];
    for (color, pixels, expected) in cases {
        let image = rasterize_png(
            &encode(color, png::BitDepth::Eight, &pixels, None, None),
            &PngLimits::default(),
        )
        .unwrap();
        assert_eq!((image.width, image.height), (2, 1));
        // The decoded plane must contain exactly one RGBA pixel per declared location.
        assert_eq!(image.rgba.len(), 2 * 4);
        assert_eq!(image.rgba, expected);
    }
}

#[test]
fn expands_palette_low_bit_gray_and_trns_without_losing_partial_alpha() {
    let palette = [200, 100, 50, 20, 40, 60];
    let indexed = encode(
        png::ColorType::Indexed,
        png::BitDepth::Two,
        &[0b00010000],
        Some(&palette),
        Some(&[0, 128]),
    );
    assert_eq!(
        rasterize_png(&indexed, &PngLimits::default()).unwrap().rgba,
        [0, 0, 0, 0, 20, 40, 60, 128]
    );
    let gray = encode(
        png::ColorType::Grayscale,
        png::BitDepth::One,
        &[0b01000000],
        None,
        None,
    );
    assert_eq!(
        rasterize_png(&gray, &PngLimits::default()).unwrap().rgba,
        [0, 0, 0, 255, 255, 255, 255, 255]
    );
    let rgb = encode(
        png::ColorType::Rgb,
        png::BitDepth::Eight,
        &[12, 34, 56, 90, 80, 70],
        None,
        Some(&[0, 12, 0, 34, 0, 56]),
    );
    assert_eq!(
        rasterize_png(&rgb, &PngLimits::default()).unwrap().rgba,
        [0, 0, 0, 0, 90, 80, 70, 255]
    );
    let gray = encode(
        png::ColorType::Grayscale,
        png::BitDepth::Eight,
        &[10, 20],
        None,
        Some(&[0, 10]),
    );
    assert_eq!(
        rasterize_png(&gray, &PngLimits::default()).unwrap().rgba,
        [0, 0, 0, 0, 20, 20, 20, 255]
    );
}

#[test]
fn decodes_original_adam7_fixture_and_split_idat_streams() {
    // The 2×2 Adam7 passes contain p00, then p10, then the second row.
    let raw = [
        0, 255, 0, 0, 255, 0, 0, 255, 0, 255, 0, 0, 0, 255, 255, 255, 255, 255, 255,
    ];
    let bytes = raw_png(2, 2, true, &raw);
    assert_eq!(
        rasterize_png(&bytes, &PngLimits::default()).unwrap().rgba,
        [
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255
        ]
    );
    let size = u32::from_be_bytes(bytes[33..37].try_into().unwrap()) as usize;
    let payload = &bytes[41..41 + size];
    let mut split = bytes[..33].to_vec();
    split.extend_from_slice(&chunk(b"IDAT", &payload[..size / 2]));
    split.extend_from_slice(&chunk(b"IDAT", &payload[size / 2..]));
    split.extend_from_slice(&chunk(b"IEND", &[]));
    assert_eq!(
        rasterize_png(&split, &PngLimits::default()).unwrap(),
        rasterize_png(&bytes, &PngLimits::default()).unwrap()
    );
}

#[test]
fn accepts_only_explicit_srgb_profile_metadata() {
    let bytes = encode(
        png::ColorType::Rgba,
        png::BitDepth::Eight,
        &[10, 20, 30, 255, 40, 50, 60, 255],
        None,
        None,
    );
    let mut tagged = insert(&bytes, b"sRGB", &[0]);
    tagged = insert(&tagged, b"gAMA", &45455_u32.to_be_bytes());
    let primaries = [31270_u32, 32900, 64000, 33000, 30000, 60000, 15000, 6000];
    let chroma: Vec<u8> = primaries.into_iter().flat_map(u32::to_be_bytes).collect();
    tagged = insert(&tagged, b"cHRM", &chroma);
    assert_eq!(
        rasterize_png(&bytes, &PngLimits::default()).unwrap(),
        rasterize_png(&tagged, &PngLimits::default()).unwrap()
    );
    for (kind, payload) in [
        (b"gAMA", 100000_u32.to_be_bytes().to_vec()),
        (b"cHRM", vec![0; 32]),
        (b"sRGB", vec![9]),
        (b"iCCP", b"profile\0\0invalid".to_vec()),
        (b"cICP", vec![9, 16, 0, 1]),
        (b"mDCV", vec![0; 24]),
        (b"cLLI", vec![0; 8]),
        (b"eXIf", vec![0; 8]),
    ] {
        assert!(
            matches!(
                rasterize_png(&insert(&bytes, kind, &payload), &PngLimits::default()),
                Err(AssetError::Unsupported(_))
            ),
            "{kind:?}"
        );
    }
    // Compressed metadata is rejected before a decompression bomb or malformed stream is parsed.
    assert!(matches!(
        rasterize_png(
            &insert(&bytes, b"zTXt", b"comment\0\0bad-zlib"),
            &PngLimits::default()
        ),
        Err(AssetError::Unsupported(_))
    ));
}

#[test]
fn rejects_animation_sixteen_bit_bad_crc_and_malformed_streams() {
    let bytes = encode(
        png::ColorType::Rgba,
        png::BitDepth::Eight,
        &[1, 2, 3, 255, 4, 5, 6, 255],
        None,
        None,
    );
    for kind in [b"acTL", b"fcTL", b"fdAT"] {
        assert!(matches!(
            rasterize_png(&insert(&bytes, kind, &[0; 8]), &PngLimits::default()),
            Err(AssetError::Unsupported(_))
        ));
    }
    let sixteen = encode(
        png::ColorType::Rgba,
        png::BitDepth::Sixteen,
        &[0; 16],
        None,
        None,
    );
    assert!(matches!(
        rasterize_png(&sixteen, &PngLimits::default()),
        Err(AssetError::Unsupported(_))
    ));
    for end in [0, 1, 7, 8, 20, bytes.len() - 1] {
        assert!(rasterize_png(&bytes[..end], &PngLimits::default()).is_err());
    }
    let mut bad = bytes.clone();
    *bad.last_mut().unwrap() ^= 1;
    assert!(matches!(
        rasterize_png(&bad, &PngLimits::default()),
        Err(AssetError::Invalid(_))
    ));
    let mut bad = bytes[..33].to_vec();
    bad.extend_from_slice(&chunk(b"IDAT", b"not-a-zlib-stream"));
    bad.extend_from_slice(&chunk(b"IEND", &[]));
    assert!(rasterize_png(&bad, &PngLimits::default()).is_err());
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(rasterize_png(&trailing, &PngLimits::default()).is_err());
    let size = u32::from_be_bytes(bytes[33..37].try_into().unwrap()) as usize;
    let mut payload = bytes[41..41 + size].to_vec();
    *payload.last_mut().unwrap() ^= 1;
    let mut adler = bytes[..33].to_vec();
    adler.extend_from_slice(&chunk(b"IDAT", &payload));
    adler.extend_from_slice(&chunk(b"IEND", &[]));
    assert!(rasterize_png(&adler, &PngLimits::default()).is_err());
    let mut payload = bytes[41..41 + size].to_vec();
    payload.extend_from_slice(&[0xde, 0xad]);
    let mut extra = bytes[..33].to_vec();
    extra.extend_from_slice(&chunk(b"IDAT", &payload));
    extra.extend_from_slice(&chunk(b"IEND", &[]));
    assert!(rasterize_png(&extra, &PngLimits::default()).is_err());
    assert!(rasterize_png(&insert(&bytes, b"xXYZ", &[]), &PngLimits::default()).is_err());
}

#[test]
fn refuses_input_pixel_metadata_output_scratch_and_allocation_bombs() {
    let bytes = encode(
        png::ColorType::Rgba,
        png::BitDepth::Eight,
        &[1, 2, 3, 255, 4, 5, 6, 255],
        None,
        None,
    );
    let defaults = PngLimits::default();
    for limits in [
        PngLimits {
            max_input_bytes: bytes.len() - 1,
            ..defaults.clone()
        },
        PngLimits {
            max_pixels: 1,
            ..defaults.clone()
        },
        PngLimits {
            max_metadata_bytes: 24,
            ..defaults.clone()
        },
        PngLimits {
            max_output_bytes: 7,
            ..defaults.clone()
        },
        PngLimits {
            max_decoder_bytes: 1,
            ..defaults.clone()
        },
        PngLimits {
            max_allocation_bytes: 8,
            ..defaults.clone()
        },
    ] {
        assert!(matches!(
            rasterize_png(&bytes, &limits),
            Err(AssetError::Limit(_))
        ));
    }
    let bomb = raw_png(1, 1, false, &vec![0; 65536]);
    assert!(matches!(
        rasterize_png(&bomb, &defaults),
        Err(AssetError::Limit(_))
    ));
    let small = raw_png(1, 1, false, &[0, 1]);
    assert!(rasterize_png(&small, &defaults).is_err());
    let huge = raw_png(u32::MAX, u32::MAX, false, &[]);
    assert!(matches!(
        rasterize_png(&huge, &defaults),
        Err(AssetError::Limit(_))
    ));
}
