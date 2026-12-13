use rve_graphics::{AssetError, PngLimits, decode_indexed_png, rasterize_png};
use std::io::Write;

// Each literal fixture declares depth, width, height, packed scanlines and expected real indices.
type PackedCase<'a> = (u8, u32, u32, &'a [u8], &'a [u8]);

fn chunk(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    // Handwritten chunk framing keeps malformed fixtures independent of PNG encoder admission.
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    bytes.extend_from_slice(kind);
    bytes.extend_from_slice(payload);
    bytes.extend_from_slice(&crc32fast::hash(&bytes[4..]).to_be_bytes());
    bytes
}

fn png(
    size: [u32; 2],
    depth: u8,
    interlaced: bool,
    palette: Option<&[u8]>,
    transparency: Option<&[u8]>,
    raw: &[u8],
) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::new();
    header.extend_from_slice(&size[0].to_be_bytes());
    header.extend_from_slice(&size[1].to_be_bytes());
    header.extend_from_slice(&[depth, 3, 0, 0, u8::from(interlaced)]);
    bytes.extend_from_slice(&chunk(b"IHDR", &header));
    if let Some(palette) = palette {
        bytes.extend_from_slice(&chunk(b"PLTE", palette));
    }
    if let Some(transparency) = transparency {
        bytes.extend_from_slice(&chunk(b"tRNS", transparency));
    }
    let mut compressor =
        flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    compressor.write_all(raw).unwrap();
    bytes.extend_from_slice(&chunk(b"IDAT", &compressor.finish().unwrap()));
    bytes.extend_from_slice(&chunk(b"IEND", &[]));
    bytes
}

fn insert(bytes: &[u8], kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut result = bytes[..33].to_vec();
    result.extend_from_slice(&chunk(kind, payload));
    result.extend_from_slice(&bytes[33..]);
    result
}

#[test]
fn preserves_all_index_depths_odd_rows_duplicate_colors_and_palette_alpha() {
    let rgb = [200, 100, 50, 200, 100, 50, 10, 20, 30];
    let cases: &[PackedCase<'_>] = &[
        (
            1,
            9,
            2,
            &[0, 0x5a, 0xff, 0, 0xa5, 0x7f],
            &[0, 1, 0, 1, 1, 0, 1, 0, 1, 1, 0, 1, 0, 0, 1, 0, 1, 0],
        ),
        (2, 3, 1, &[0, 0x1b], &[0, 1, 2]),
        (4, 3, 1, &[0, 0x01, 0x2f], &[0, 1, 2]),
        (8, 3, 1, &[0, 0, 1, 2], &[0, 1, 2]),
    ];
    for &(depth, width, height, raw, expected) in cases {
        let entries = if depth == 1 { 2 } else { 3 };
        let bytes = png(
            [width, height],
            depth,
            false,
            Some(&rgb[..entries * 3]),
            Some(&[0, 128]),
            raw,
        );
        let image = decode_indexed_png(&bytes, &PngLimits::default()).unwrap();
        assert_eq!((image.width, image.height), (width, height));
        assert_eq!(image.indices, expected, "depth {depth}");
        assert_eq!(image.max_index, if depth == 1 { 1 } else { 2 });
        assert_eq!(image.palette[0], [200, 100, 50, 0]);
        assert_eq!(image.palette[1], [200, 100, 50, 128]);
        if entries == 3 {
            assert_eq!(image.palette[2], [10, 20, 30, 255]);
        }
        // Legacy expansion still canonicalizes transparent RGB; retained indexed declarations do not.
        let expanded: Vec<u8> = expected
            .iter()
            .flat_map(|&index| {
                let color = image.palette[usize::from(index)];
                if color[3] == 0 { [0; 4] } else { color }
            })
            .collect();
        assert_eq!(
            rasterize_png(&bytes, &PngLimits::default()).unwrap().rgba,
            expanded
        );
    }
}

#[test]
fn deinterlaces_handwritten_adam7_indices_at_every_index_depth() {
    let palette = [255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255];
    let cases: &[(u8, &[u8], &[u8])] = &[
        (
            1,
            &[0, 0x7f, 0, 0x7f, 0, 0x3f, 0, 0xff, 0, 0xff, 0, 0xbf],
            &[0, 1, 0, 1, 0, 1, 0, 1, 0],
        ),
        (
            2,
            &[0, 0x3f, 0, 0xbf, 0, 0x8f, 0, 0x7f, 0, 0xff, 0, 0xc7],
            &[0, 1, 2, 3, 0, 1, 2, 3, 0],
        ),
        (
            4,
            &[0, 0x0f, 0, 0x2f, 0, 0x20, 0, 0x1f, 0, 0x3f, 0, 0x30, 0x1f],
            &[0, 1, 2, 3, 0, 1, 2, 3, 0],
        ),
        (
            8,
            &[0, 0, 0, 2, 0, 2, 0, 0, 1, 0, 3, 0, 3, 0, 1],
            &[0, 1, 2, 3, 0, 1, 2, 3, 0],
        ),
    ];
    for &(depth, raw, expected) in cases {
        // These pass streams are literal Adam7 coordinates, with deliberately nonzero padding.
        let entries = if depth == 1 { 2 } else { 4 };
        let bytes = png(
            [3, 3],
            depth,
            true,
            Some(&palette[..entries * 3]),
            None,
            raw,
        );
        let image = decode_indexed_png(&bytes, &PngLimits::default()).unwrap();
        assert_eq!(image.indices, expected, "Adam7 depth {depth}");
        assert_eq!(image.max_index, if depth == 1 { 1 } else { 3 });
    }
}

#[test]
fn accepts_palette_boundaries_and_rejects_incomplete_or_oversized_entries() {
    for depth in [1, 2, 4, 8] {
        let entries = 1_usize << depth;
        let palette = [12, 34, 56].repeat(entries);
        let image = decode_indexed_png(
            &png([1, 1], depth, false, Some(&palette), None, &[0, 0xff]),
            &PngLimits::default(),
        )
        .unwrap();
        assert_eq!(image.palette.len(), entries);
        assert_eq!(image.indices, [(entries - 1) as u8]);
        assert_eq!(image.max_index, (entries - 1) as u8);
        // Vary only PLTE. Index zero exists in every valid nonempty palette.
        for length in 0..=771 {
            let bytes = png(
                [1, 1],
                depth,
                false,
                Some(&vec![200; length]),
                None,
                &[0, 0],
            );
            let result = decode_indexed_png(&bytes, &PngLimits::default());
            if length > 0 && length % 3 == 0 && length / 3 <= entries {
                assert_eq!(result.unwrap().palette.len(), length / 3);
            } else {
                assert!(
                    matches!(result, Err(AssetError::Invalid(_))),
                    "{depth} bits, {length} bytes"
                );
            }
        }
    }
}

#[test]
fn rejects_real_missing_indices_but_ignores_packed_row_padding() {
    let palette = [255, 0, 0, 0, 255, 0, 0, 0, 255];
    for (depth, valid, invalid) in [
        (2, vec![0, 0x1b], vec![0, 0x1f]),
        (4, vec![0, 0x01, 0x2f], vec![0, 0x01, 0x3f]),
        (8, vec![0, 0, 1, 2], vec![0, 0, 1, 3]),
    ] {
        let image = decode_indexed_png(
            &png([3, 1], depth, false, Some(&palette), None, &valid),
            &PngLimits::default(),
        )
        .unwrap();
        assert_eq!(image.indices, [0, 1, 2]);
        assert_eq!(image.max_index, 2);
        assert!(matches!(
            decode_indexed_png(
                &png([3, 1], depth, false, Some(&palette), None, &invalid),
                &PngLimits::default()
            ),
            Err(AssetError::Invalid(_))
        ));
    }
    assert!(
        decode_indexed_png(
            &png([1, 1], 1, false, Some(&palette[..3]), None, &[0, 0x80]),
            &PngLimits::default()
        )
        .is_err()
    );
}

#[test]
fn eight_bit_reuse_validates_late_indices_and_dimension_limits() {
    // Several rows and an odd width exercise the complete decoded plane, not only its first row.
    let palette = [255, 0, 0, 0, 255, 0, 0, 0, 255];
    let expected: Vec<u8> = (0..514).map(|index| (index % 3) as u8).collect();
    let mut rows = Vec::new();
    for row in expected.chunks_exact(257) {
        rows.push(0);
        rows.extend_from_slice(row);
    }
    let valid = png([257, 2], 8, false, Some(&palette), None, &rows);
    let image = decode_indexed_png(&valid, &PngLimits::default()).unwrap();
    assert_eq!(image.indices, expected);
    assert_eq!(image.max_index, 2);
    let limits = PngLimits {
        max_pixels: 513,
        ..PngLimits::default()
    };
    assert!(decode_indexed_png(&valid, &limits).is_err());
    // Invalid data at the very end must never escape as a partially validated image.
    *rows.last_mut().unwrap() = 3;
    let invalid = png([257, 2], 8, false, Some(&palette), None, &rows);
    assert!(matches!(
        decode_indexed_png(&invalid, &PngLimits::default()),
        Err(AssetError::Invalid(_))
    ));

    // Adam7 reconstruction also has to check a bad index in a later pass.
    let adam7 = [0, 0, 0, 2, 0, 2, 0, 0, 1, 0, 2, 0, 2, 0, 3];
    let invalid = png([3, 3], 8, true, Some(&palette), None, &adam7);
    assert!(matches!(
        decode_indexed_png(&invalid, &PngLimits::default()),
        Err(AssetError::Invalid(_))
    ));
}

#[test]
fn validates_palette_presence_transparency_cardinality_and_chunk_order() {
    let palette = [200, 100, 50, 20, 40, 60];
    assert!(
        decode_indexed_png(
            &png([1, 1], 8, false, None, None, &[0, 0]),
            &PngLimits::default()
        )
        .is_err()
    );
    assert!(
        decode_indexed_png(
            &png(
                [1, 1],
                8,
                false,
                Some(&palette),
                Some(&[0, 128, 255]),
                &[0, 0]
            ),
            &PngLimits::default()
        )
        .is_err()
    );
    let bytes = png([1, 1], 8, false, Some(&palette), None, &[0, 0]);
    assert!(decode_indexed_png(&insert(&bytes, b"tRNS", &[128]), &PngLimits::default()).is_err());
    for kind in [b"PLTE", b"tRNS"] {
        let malformed = insert(
            &bytes,
            kind,
            if kind == b"PLTE" { &palette } else { &[128] },
        );
        assert!(decode_indexed_png(&malformed, &PngLimits::default()).is_err());
    }
    let opaque = decode_indexed_png(&bytes, &PngLimits::default()).unwrap();
    assert_eq!(opaque.palette, [[200, 100, 50, 255], [20, 40, 60, 255]]);
    let empty_alpha = decode_indexed_png(
        &png([1, 1], 8, false, Some(&palette), Some(&[]), &[0, 0]),
        &PngLimits::default(),
    )
    .unwrap();
    assert_eq!(empty_alpha, opaque);
}

#[test]
fn retains_static_srgb_crc_exact_inflate_and_finalization_admission() {
    let bytes = png([1, 1], 8, false, Some(&[200, 100, 50]), None, &[0, 0]);
    for kind in [b"acTL", b"fcTL", b"fdAT", b"iCCP", b"cICP", b"zTXt"] {
        assert!(matches!(
            decode_indexed_png(&insert(&bytes, kind, &[0; 8]), &PngLimits::default()),
            Err(AssetError::Unsupported(_))
        ));
    }
    assert!(
        decode_indexed_png(
            &insert(&bytes, b"gAMA", &100_000_u32.to_be_bytes()),
            &PngLimits::default()
        )
        .is_err()
    );
    let tagged = insert(&bytes, b"sRGB", &[0]);
    assert_eq!(
        decode_indexed_png(&tagged, &PngLimits::default()).unwrap(),
        decode_indexed_png(&bytes, &PngLimits::default()).unwrap()
    );
    for end in [0, 7, 8, 32, bytes.len() - 1] {
        assert!(decode_indexed_png(&bytes[..end], &PngLimits::default()).is_err());
    }
    let mut bad_crc = bytes.clone();
    *bad_crc.last_mut().unwrap() ^= 1;
    assert!(decode_indexed_png(&bad_crc, &PngLimits::default()).is_err());
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(decode_indexed_png(&trailing, &PngLimits::default()).is_err());
    assert!(
        decode_indexed_png(
            &png([1, 1], 8, false, Some(&[200, 100, 50]), None, &[0]),
            &PngLimits::default()
        )
        .is_err()
    );
    assert!(matches!(
        decode_indexed_png(
            &png([1, 1], 8, false, Some(&[200, 100, 50]), None, &[0; 65_536]),
            &PngLimits::default()
        ),
        Err(AssetError::Limit(_))
    ));
    // Replace only IDAT framing, keeping a valid stream followed by unused compressed bytes.
    let idat = 33 + 12 + 3;
    let length = u32::from_be_bytes(bytes[idat..idat + 4].try_into().unwrap()) as usize;
    let compressed = &bytes[idat + 8..idat + 8 + length];
    let mut split = bytes[..idat].to_vec();
    split.extend_from_slice(&chunk(b"IDAT", &compressed[..compressed.len() / 2]));
    split.extend_from_slice(&chunk(b"IDAT", &compressed[compressed.len() / 2..]));
    split.extend_from_slice(&chunk(b"IEND", &[]));
    assert_eq!(
        decode_indexed_png(&split, &PngLimits::default()).unwrap(),
        decode_indexed_png(&bytes, &PngLimits::default()).unwrap()
    );
    let mut extra = compressed.to_vec();
    extra.extend_from_slice(&[0xde, 0xad]);
    let mut unused = bytes[..idat].to_vec();
    unused.extend_from_slice(&chunk(b"IDAT", &extra));
    unused.extend_from_slice(&chunk(b"IEND", &[]));
    assert!(decode_indexed_png(&unused, &PngLimits::default()).is_err());
    let mut bad_adler = compressed.to_vec();
    *bad_adler.last_mut().unwrap() ^= 1;
    let mut adler = bytes[..idat].to_vec();
    adler.extend_from_slice(&chunk(b"IDAT", &bad_adler));
    adler.extend_from_slice(&chunk(b"IEND", &[]));
    assert!(decode_indexed_png(&adler, &PngLimits::default()).is_err());
}

#[test]
fn accounts_palette_and_packed_unpacked_storage_before_decode() {
    let palette = [12, 34, 56].repeat(256);
    let bytes = png([1, 1], 8, false, Some(&palette), None, &[0, 255]);
    let defaults = PngLimits::default();
    let exact_model = 128 * 1024 + 8 + 256 * 4;
    let accepted = PngLimits {
        max_decoder_bytes: 128 * 1024,
        max_allocation_bytes: exact_model,
        ..defaults.clone()
    };
    let image = decode_indexed_png(&bytes, &accepted).unwrap();
    assert_eq!(image.max_index, 255);
    assert_eq!(image.indices, [255]);
    assert!(image.indices.capacity() + image.palette.capacity() * 4 <= exact_model);
    for limits in [
        PngLimits {
            max_input_bytes: bytes.len() - 1,
            ..defaults.clone()
        },
        PngLimits {
            max_pixels: 0,
            ..defaults.clone()
        },
        PngLimits {
            max_output_bytes: 3,
            ..defaults.clone()
        },
        PngLimits {
            max_metadata_bytes: 24,
            ..defaults.clone()
        },
        PngLimits {
            max_decoder_bytes: 1,
            ..defaults.clone()
        },
        PngLimits {
            max_allocation_bytes: exact_model - 1,
            ..accepted
        },
    ] {
        assert!(matches!(
            decode_indexed_png(&bytes, &limits),
            Err(AssetError::Limit(_))
        ));
    }
}

#[test]
fn rejects_nonindexed_and_sixteen_bit_inputs_without_implicit_conversion() {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&[200, 100, 50, 128])
            .unwrap();
    }
    assert!(matches!(
        decode_indexed_png(&bytes, &PngLimits::default()),
        Err(AssetError::Unsupported(_))
    ));
    assert!(matches!(
        decode_indexed_png(
            &png([1, 1], 16, false, Some(&[0, 0, 0]), None, &[0, 0, 0]),
            &PngLimits::default()
        ),
        Err(AssetError::Unsupported(_))
    ));
}
