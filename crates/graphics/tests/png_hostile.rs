//! Bounded deterministic malformed-PNG corpus against the public decoder.
use rve_graphics::{PngLimits, decode_indexed_png, rasterize_png};
use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};

fn fixture() -> Vec<u8> {
    let mut png = Vec::new();
    let pixels: Vec<u8> = (0..8 * 8 * 4)
        .map(|index| ((index * 73 + 11) % 256) as u8)
        .collect();
    {
        let mut encoder = png::Encoder::new(&mut png, 8, 8);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&pixels)
            .unwrap();
    }
    png
}

fn indexed_fixture() -> Vec<u8> {
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, 8, 8);
        encoder.set_color(png::ColorType::Indexed);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_palette(vec![255, 0, 0, 0, 255, 0, 0, 0, 255, 10, 20, 30]);
        encoder.set_trns(vec![0, 64, 128, 255]);
        let pixels: Vec<_> = (0..64).map(|index| index % 4).collect();
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&pixels)
            .unwrap();
    }
    png
}

fn limits() -> PngLimits {
    PngLimits {
        max_input_bytes: 4096,
        max_pixels: 4096,
        max_output_bytes: 16_384,
        max_metadata_bytes: 4096,
        max_decoder_bytes: 1_048_576,
        max_allocation_bytes: 2_097_152,
    }
}

fn check(data: &[u8], case: usize) {
    // Every malformed input must return normally; successful decodes obey declared bounds.
    let outcome = catch_unwind(AssertUnwindSafe(|| rasterize_png(data, &limits())));
    assert!(
        outcome.is_ok(),
        "decoder panicked for deterministic case {case}"
    );
    let rgba = outcome.unwrap();
    if let Ok(image) = &rgba {
        let pixels = u64::from(image.width) * u64::from(image.height);
        assert!(pixels > 0 && pixels <= 4096, "case {case}");
        assert_eq!(image.rgba.len() as u64, pixels * 4, "case {case}");
        assert!(image.rgba.len() <= 16_384, "case {case}");
        assert!(
            image
                .rgba
                .chunks_exact(4)
                .all(|pixel| pixel[3] != 0 || pixel[..3] == [0, 0, 0]),
            "case {case}"
        );
    }
    // The separately exposed indexed decoder must also remain bounded and internally consistent.
    let indexed = catch_unwind(AssertUnwindSafe(|| decode_indexed_png(data, &limits())));
    assert!(indexed.is_ok(), "indexed decoder panicked for case {case}");
    let indexed = indexed.unwrap();
    if let Ok(image) = &indexed {
        let pixels = u64::from(image.width) * u64::from(image.height);
        assert!(pixels > 0 && pixels <= 4096, "case {case}");
        assert_eq!(image.indices.len() as u64, pixels, "case {case}");
        assert!(
            !image.palette.is_empty() && image.palette.len() <= 256,
            "case {case}"
        );
        assert!(
            image
                .indices
                .iter()
                .all(|&index| usize::from(index) < image.palette.len()),
            "case {case}"
        );
        assert_eq!(
            image.indices.iter().copied().max(),
            Some(image.max_index),
            "case {case}"
        );
    }
    if let (Ok(rgba), Ok(indexed)) = (&rgba, &indexed) {
        // The two public decoding paths must agree on visible indexed pixels.
        assert_eq!((rgba.width, rgba.height), (indexed.width, indexed.height));
        for (pixel, &index) in rgba.rgba.chunks_exact(4).zip(&indexed.indices) {
            let mut expected = indexed.palette[usize::from(index)];
            if expected[3] == 0 {
                expected[..3].fill(0);
            }
            assert_eq!(pixel, expected, "case {case}");
        }
    }
}

fn ranges(data: &[u8]) -> Vec<(usize, usize)> {
    let mut chunks = Vec::new();
    let mut offset = 8;
    while offset < data.len() {
        let len = u32::from_be_bytes(data[offset..offset + 4].try_into().unwrap()) as usize;
        let end = offset + len + 12;
        assert!(end <= data.len());
        chunks.push((offset, end));
        offset = end;
    }
    chunks
}

#[test]
fn truncated_and_crc_valid_mutations_never_panic_or_escape_output_budget() {
    let original = fixture();
    let image = rasterize_png(&original, &limits()).unwrap();
    assert_eq!((image.width, image.height), (8, 8));
    let expected: Vec<u8> = (0..8 * 8 * 4)
        .map(|index| ((index * 73 + 11) % 256) as u8)
        .collect();
    assert_eq!(image.rgba, expected);
    let indexed = indexed_fixture();
    let decoded_indexed = decode_indexed_png(&indexed, &limits()).unwrap();
    assert_eq!(
        decoded_indexed.indices,
        (0..64).map(|index| index % 4).collect::<Vec<_>>()
    );
    assert_eq!(decoded_indexed.palette.len(), 4);
    for original in [original, indexed] {
        let chunks = ranges(&original);
        // Every proper prefix loses a required header, payload, checksum or IEND.
        for end in 0..original.len() {
            assert!(
                rasterize_png(&original[..end], &limits()).is_err(),
                "prefix {end}"
            );
            assert!(
                decode_indexed_png(&original[..end], &limits()).is_err(),
                "indexed prefix {end}"
            );
        }
        let mut state = 0x8d26_4713_51ac_ef79_u64;
        let mut unique = BTreeSet::new();
        for case in 0..2048 {
            // Fixed-seed mutations cover framing and compressed bytes reproducibly.
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let (start, end) = chunks[(state as usize) % chunks.len()];
            let mut mutated = original.clone();
            let offset = start + 4 + ((state >> 8) as usize % (end - start - 8));
            mutated[offset] ^= 1 << ((state >> 48) & 7);
            if case % 2 == 0 {
                // Recompute the chunk CRC so malformed payloads can reach deeper decoder stages.
                let crc = crc32fast::hash(&mutated[start + 4..end - 4]);
                mutated[end - 4..end].copy_from_slice(&crc.to_be_bytes());
            }
            unique.insert(mutated.clone());
            check(&mutated, case);
        }
        // Guard against a weak generator silently repeating only a handful of cases.
        assert!(
            unique.len() >= 128,
            "only {} distinct mutations",
            unique.len()
        );
    }
}
