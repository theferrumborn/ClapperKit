use super::*;

#[test]
fn uniform_cell_reuse_keeps_all_alpha_codes_and_mixed_cells_exact() {
    let converter = ColorConverter::new();
    for alpha in 0..=255u8 {
        let mut frame = Frame {
            width: 66,
            height: 34,
            rgba: [alpha.wrapping_mul(37), 173, 47, alpha].repeat(66 * 34),
        };
        // Include a second run and a nonuniform cell between repeated colors.
        for row in 12..24 {
            for column in 10..40 {
                frame.rgba[(row * 66 + column) * 4..(row * 66 + column) * 4 + 4]
                    .copy_from_slice(&[19, 41, 231, alpha]);
            }
        }
        frame.rgba[(15 * 66 + 15) * 4] ^= 127;
        let strides = [73, 38, 40];
        let mut actual = [vec![231; 73 * 34], vec![231; 38 * 17], vec![231; 40 * 17]];
        let mut expected = actual.clone();
        let [y, u, v] = &mut actual;
        converter
            .convert_cells_with_reuse::<true, true, true>(
                &frame,
                [y, u, v],
                strides,
                &AtomicBool::new(false),
            )
            .unwrap();
        let [y, u, v] = &mut expected;
        converter
            .convert_into_baseline(&frame, [y, u, v], strides, &AtomicBool::new(false))
            .unwrap();
        assert_eq!(actual, expected, "alpha={alpha}");
    }
}

#[test]
#[ignore = "manual release uniform-cell reuse conversion benchmark"]
fn uniform_cell_reuse_benchmark() {
    let converter = ColorConverter::new();
    for mode in 0..3 {
        let mut frame = cell_fixture(1920, 1080, mode != 2);
        if mode == 0 {
            // Synthetic graphic bands preserve long repeated-color cell runs.
            for row in 0..1080usize {
                for column in 0..1920usize {
                    let band = (row / 180 + column / 320) as u8;
                    frame.rgba[(row * 1920 + column) * 4..(row * 1920 + column) * 4 + 4]
                        .copy_from_slice(&[band.wrapping_mul(31), 173, 47, 193]);
                }
            }
        }
        let mut planes = [vec![0; 1920 * 1080], vec![0; 960 * 540], vec![0; 960 * 540]];
        let mut expected = planes.clone();
        let [y, u, v] = &mut expected;
        converter
            .convert_into_baseline(&frame, [y, u, v], [1920, 960, 960], &AtomicBool::new(false))
            .unwrap();
        for round in 0..8 {
            for reuse in if round % 2 == 0 {
                [false, true]
            } else {
                [true, false]
            } {
                let start = Instant::now();
                for _ in 0..5 {
                    let [y, u, v] = &mut planes;
                    if mode == 2 && !reuse {
                        converter
                            .convert_cells_with_reuse::<false, false, false>(
                                std::hint::black_box(&frame),
                                [y, u, v],
                                [1920, 960, 960],
                                &AtomicBool::new(false),
                            )
                            .unwrap();
                    } else if mode == 2 {
                        converter
                            .convert_cells::<false, false>(
                                std::hint::black_box(&frame),
                                [y, u, v],
                                [1920, 960, 960],
                                &AtomicBool::new(false),
                            )
                            .unwrap();
                    } else if reuse {
                        converter
                            .convert_cells::<true, false>(
                                std::hint::black_box(&frame),
                                [y, u, v],
                                [1920, 960, 960],
                                &AtomicBool::new(false),
                            )
                            .unwrap();
                    } else {
                        converter
                            .convert_cells_with_reuse::<true, false, false>(
                                std::hint::black_box(&frame),
                                [y, u, v],
                                [1920, 960, 960],
                                &AtomicBool::new(false),
                            )
                            .unwrap();
                    }
                    std::hint::black_box(&planes);
                }
                eprintln!(
                    "cell_reuse mode={mode} round={round} reuse={reuse} ms={:.6}",
                    start.elapsed().as_secs_f64() * 200.0
                );
                assert_eq!(planes, expected);
            }
        }
    }
}

#[test]
fn solid_frame_fill_preserves_every_alpha_padding_and_unsampled_changes() {
    let converter = ColorConverter::new();
    for alpha in 0..=255u8 {
        let color = [alpha.wrapping_mul(37), alpha.wrapping_add(91), 173, alpha];
        let mut frame = Frame {
            width: 66,
            height: 34,
            rgba: color.repeat(66 * 34),
        };
        for changed in [false, true] {
            if changed {
                // This point lies between the distributed selector's probes.
                let index = frame.rgba.len() - 66 * 4 * 3;
                frame.rgba[index] ^= 127;
            }
            let strides = [73, 38, 40];
            let mut actual = [vec![231; 73 * 34], vec![231; 38 * 17], vec![231; 40 * 17]];
            let mut expected = actual.clone();
            let [y, u, v] = &mut actual;
            converter
                .convert_into(&frame, [y, u, v], strides, &AtomicBool::new(false))
                .unwrap();
            let [y, u, v] = &mut expected;
            converter
                .convert_into_baseline(&frame, [y, u, v], strides, &AtomicBool::new(false))
                .unwrap();
            assert_eq!(actual, expected, "alpha={alpha} changed={changed}");
        }
    }
    let frame = Frame {
        width: 2,
        height: 2,
        rgba: vec![255; 16],
    };
    let mut planes = [vec![231; 4], vec![231; 1], vec![231; 1]];
    let [y, u, v] = &mut planes;
    assert!(matches!(
        converter.convert_into(&frame, [y, u, v], [2, 1, 1], &AtomicBool::new(true)),
        Err(MediaError::Cancelled)
    ));
    assert!(planes.iter().flatten().all(|&value| value == 231));
}

#[test]
fn solid_verification_rejects_changes_in_every_chunk_and_tail_byte() {
    let mut frame = Frame {
        width: 66,
        height: 34,
        rgba: [17, 83, 194, 127].repeat(66 * 34),
    };
    let cancel = AtomicBool::new(false);
    assert!(ColorConverter::is_solid(&frame, &cancel).unwrap());
    // Exercise the reordered scan and the short final chunk independently.
    for index in 0..frame.rgba.len() {
        frame.rgba[index] ^= 1;
        assert!(
            !ColorConverter::is_solid(&frame, &cancel).unwrap(),
            "byte {index}"
        );
        frame.rgba[index] ^= 1;
    }
    // A larger frame also crosses the boundary between the tail and body scans.
    frame.width = 194;
    frame.height = 194;
    frame.rgba = [17, 83, 194, 127].repeat(194 * 194);
    let split = frame.rgba.len().saturating_sub(64 * 1024) / 4096 * 4096;
    for index in (0..frame.rgba.len())
        .step_by(4093)
        .chain([split - 1, split, frame.rgba.len() - 1])
    {
        frame.rgba[index] ^= 1;
        assert!(
            !ColorConverter::is_solid(&frame, &cancel).unwrap(),
            "byte {index}"
        );
        frame.rgba[index] ^= 1;
    }
}

#[test]
#[ignore = "manual release conversion-only benchmark"]
fn solid_frame_conversion_benchmark() {
    let converter = ColorConverter::new();
    for mode in 0..6 {
        let mut frame = match mode {
            0 | 2 | 5 => Frame {
                width: 1920,
                height: 1080,
                rgba: [91, 173, 47, 255].repeat(1920 * 1080),
            },
            1 => Frame {
                width: 1920,
                height: 1080,
                rgba: vec![0; 1920 * 1080 * 4],
            },
            3 => cell_fixture(1920, 1080, false),
            _ => cell_fixture(1920, 1080, true),
        };
        if mode == 2 {
            // A late unsampled exception forces a full scan and then the old cell path.
            let index = frame.rgba.len() - 1920 * 4 * 3;
            frame.rgba[index] ^= 127;
        } else if mode == 5 {
            // An early unsampled exception exposes the tail-first tradeoff.
            frame.rgba[1920 * 4 * 3] ^= 127;
        }
        let mut planes = [vec![0; 1920 * 1080], vec![0; 960 * 540], vec![0; 960 * 540]];
        for trial in 0..9 {
            for optimized in if trial % 2 == 0 {
                [false, true]
            } else {
                [true, false]
            } {
                let start = Instant::now();
                for _ in 0..5 {
                    let [y, u, v] = &mut planes;
                    if optimized {
                        converter
                            .convert_into(
                                std::hint::black_box(&frame),
                                [y, u, v],
                                [1920, 960, 960],
                                &AtomicBool::new(false),
                            )
                            .unwrap();
                    } else {
                        converter
                            .convert_into_paths::<true, false>(
                                std::hint::black_box(&frame),
                                [y, u, v],
                                [1920, 960, 960],
                                &AtomicBool::new(false),
                            )
                            .unwrap();
                    }
                    std::hint::black_box(&planes);
                }
                eprintln!(
                    "solid_mode={mode} trial={trial} optimized={optimized} per_frame_ms={:.6}",
                    start.elapsed().as_secs_f64() * 200.0
                );
            }
        }
    }
}

fn cell_fixture(width: u32, height: u32, uniform: bool) -> Frame {
    let mut rgba = vec![0; width as usize * height as usize * 4];
    let mut state = 0x96ab_3201_u32;
    for row in 0..height as usize {
        for column in 0..width as usize {
            let pixel = (row * width as usize + column) * 4;
            if uniform {
                let cell = (row / 2) * (width as usize / 2) + column / 2;
                rgba[pixel..pixel + 4].copy_from_slice(&[
                    cell as u8,
                    (cell >> 3) as u8,
                    (cell >> 7) as u8,
                    (cell >> 1) as u8,
                ]);
            } else {
                for channel in &mut rgba[pixel..pixel + 4] {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    *channel = (state >> 24) as u8;
                }
            }
        }
    }
    Frame {
        width,
        height,
        rgba,
    }
}

fn add_noise_cells(frame: &mut Frame) {
    // One eighth of the cells contain unrelated per-pixel RGBA, interleaved
    // with repeated-color cells to exercise a mixed graphics workload.
    let width = frame.width as usize;
    let height = frame.height as usize;
    let mut state = 0x54ab_23cd_u32;
    for row in (0..height).step_by(2) {
        for column in (0..width).step_by(2) {
            if !((row / 2) * (width / 2) + column / 2).is_multiple_of(8) {
                continue;
            }
            for dy in 0..2 {
                for dx in 0..2 {
                    let first = ((row + dy) * width + column + dx) * 4;
                    for value in &mut frame.rgba[first..first + 4] {
                        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                        *value = (state >> 24) as u8;
                    }
                }
            }
        }
    }
}

#[test]
fn uniform_cell_fast_path_preserves_original_planes_and_padding() {
    let converter = ColorConverter::new();
    for (width, height) in [(2, 2), (6, 4), (256, 256)] {
        for mode in 0..3 {
            let mut frame = cell_fixture(width, height, mode != 0);
            if mode == 2 {
                add_noise_cells(&mut frame);
            }
            let strides = [
                width as usize + 7,
                width as usize / 2 + 5,
                width as usize / 2 + 9,
            ];
            let mut actual = [
                vec![231; strides[0] * height as usize],
                vec![231; strides[1] * height as usize / 2],
                vec![231; strides[2] * height as usize / 2],
            ];
            let mut expected = actual.clone();
            let [y, u, v] = &mut actual;
            converter
                .convert_into(&frame, [y, u, v], strides, &AtomicBool::new(false))
                .unwrap();
            let [y, u, v] = &mut expected;
            converter
                .convert_into_baseline(&frame, [y, u, v], strides, &AtomicBool::new(false))
                .unwrap();
            assert_eq!(actual, expected);
        }
    }
    for (width, height) in [(0, 2), (1, 2), (2, 1), (3, 4), (4, 3)] {
        let frame = Frame {
            width,
            height,
            rgba: vec![0; width as usize * height as usize * 4],
        };
        let mut planes = [vec![231; 32], vec![231; 32], vec![231; 32]];
        let [y, u, v] = &mut planes;
        assert!(
            converter
                .convert_into(&frame, [y, u, v], [8; 3], &AtomicBool::new(false))
                .is_err()
        );
        assert!(planes.iter().flatten().all(|&value| value == 231));
    }
}

#[test]
#[ignore = "manual release microbenchmark; prints observed conversion-only timings"]
fn uniform_cell_conversion_benchmark() {
    let converter = ColorConverter::new();
    for mode in [1, 2, 0] {
        let mut frame = cell_fixture(1920, 1080, mode != 0);
        if mode == 2 {
            add_noise_cells(&mut frame);
        }
        let mut planes = [vec![0; 1920 * 1080], vec![0; 960 * 540], vec![0; 960 * 540]];
        for trial in 0..7 {
            for optimized in if trial % 2 == 0 {
                [false, true]
            } else {
                [true, false]
            } {
                let start = Instant::now();
                for _ in 0..5 {
                    let [y, u, v] = &mut planes;
                    if optimized {
                        converter
                            .convert_into(
                                std::hint::black_box(&frame),
                                [y, u, v],
                                [1920, 960, 960],
                                &AtomicBool::new(false),
                            )
                            .unwrap();
                    } else {
                        converter
                            .convert_into_baseline(
                                std::hint::black_box(&frame),
                                [y, u, v],
                                [1920, 960, 960],
                                &AtomicBool::new(false),
                            )
                            .unwrap();
                    }
                    std::hint::black_box(&planes);
                }
                eprintln!(
                    "mode={mode} trial={trial} optimized={optimized} per_frame_ms={:.6}",
                    start.elapsed().as_secs_f64() * 200.0
                );
            }
        }
    }
}

fn transparent_fixture(width: u32, height: u32, mode: u8) -> Frame {
    let mut frame = cell_fixture(width, height, mode == 5);
    if mode == 6 {
        // Renderer-produced empty pixels commonly have zero RGB as well as zero alpha.
        frame.rgba.fill(0);
        return frame;
    }
    for (index, pixel) in frame.rgba.chunks_exact_mut(4).enumerate() {
        pixel[3] = match mode {
            0 => 0,
            1 => u8::from(index % 8 == 0) * 255,
            2 => 255,
            3 => 1,
            5 => 255,
            _ => pixel[3],
        };
    }
    frame
}

#[test]
fn hidden_rgb_transparency_preserves_planes_and_near_zero_alpha() {
    let converter = ColorConverter::new();
    for (width, height) in [(2, 2), (6, 4), (256, 256)] {
        for mode in 0..7 {
            let frame = transparent_fixture(width, height, mode);
            let strides = [
                width as usize + 3,
                width as usize / 2 + 5,
                width as usize / 2 + 7,
            ];
            let mut actual = [
                vec![231; strides[0] * height as usize],
                vec![231; strides[1] * height as usize / 2],
                vec![231; strides[2] * height as usize / 2],
            ];
            let mut expected = actual.clone();
            let [y, u, v] = &mut actual;
            converter
                .convert_into(&frame, [y, u, v], strides, &AtomicBool::new(false))
                .unwrap();
            let [y, u, v] = &mut expected;
            converter
                .convert_into_baseline(&frame, [y, u, v], strides, &AtomicBool::new(false))
                .unwrap();
            assert_eq!(actual, expected, "{width}x{height} mode {mode}");
        }
    }
}

#[test]
#[ignore = "manual release microbenchmark against the prior uniform-cell selection"]
fn transparent_cell_conversion_benchmark() {
    let converter = ColorConverter::new();
    for mode in [0, 1, 2, 4, 5, 6] {
        let frame = transparent_fixture(1920, 1080, mode);
        let mut planes = [vec![0; 1920 * 1080], vec![0; 960 * 540], vec![0; 960 * 540]];
        for trial in 0..9 {
            for optimized in if trial % 2 == 0 {
                [false, true]
            } else {
                [true, false]
            } {
                let start = Instant::now();
                for _ in 0..5 {
                    let [y, u, v] = &mut planes;
                    if optimized {
                        converter
                            .convert_into_selected::<true>(
                                std::hint::black_box(&frame),
                                [y, u, v],
                                [1920, 960, 960],
                                &AtomicBool::new(false),
                            )
                            .unwrap();
                    } else {
                        // This specialization removes the new transparent-cell tests.
                        converter
                            .convert_into_selected::<false>(
                                std::hint::black_box(&frame),
                                [y, u, v],
                                [1920, 960, 960],
                                &AtomicBool::new(false),
                            )
                            .unwrap();
                    }
                    std::hint::black_box(&planes);
                }
                eprintln!(
                    "transparent_mode={mode} trial={trial} optimized={optimized} per_frame_ms={:.6}",
                    start.elapsed().as_secs_f64() * 200.0
                );
            }
        }
    }
}

#[test]
fn transfer_lookup_preserves_every_legacy_alpha_and_byte_value() {
    // Preserve every prior f32 bit, including transfer-branch and rounding boundaries.
    let actual = ColorConverter::new();
    let mut index = 0;
    for alpha in 0..256 {
        for value in 0..256 {
            let srgb = f64::from(value) / 255.0;
            let linear = if srgb <= 0.04045 {
                srgb / 12.92
            } else {
                ((srgb + 0.055) / 1.055).powf(2.4)
            };
            let flattened = linear * f64::from(alpha) / 255.0;
            let rec = if flattened < 0.018 {
                4.5 * flattened
            } else {
                1.099 * flattened.powf(0.45) - 0.099
            };
            assert_eq!(actual.rec709[index].to_bits(), (rec as f32).to_bits());
            index += 1;
        }
    }
    assert_eq!(index, 65_536);
}

#[test]
fn concurrent_converters_share_one_immutable_transfer_payload() {
    let first = ColorConverter::new();
    let expected = first.rec709.as_ptr() as usize;
    // Compare the complete table, not only the allocation identity.
    let reference = ColorConverter::build_transfer_table();
    assert_eq!(first.rec709, reference.as_slice());
    let workers: Vec<_> = (0..8)
        .map(|_| {
            std::thread::spawn(|| {
                let converter = ColorConverter::new();
                (converter.rec709.as_ptr() as usize, converter.rec709.len())
            })
        })
        .collect();
    for worker in workers {
        assert_eq!(worker.join().unwrap(), (expected, 65_536));
    }
    assert_eq!(std::mem::size_of_val(first.rec709), 262_144);
}

#[test]
#[ignore = "manual release setup benchmark; excludes all frame processing"]
fn shared_transfer_setup_benchmark() {
    // Warm initialization is explicit: this does not measure cold startup.
    std::hint::black_box(ColorConverter::new());
    for trial in 0..9 {
        for shared in if trial % 2 == 0 {
            [false, true]
        } else {
            [true, false]
        } {
            let iterations = if shared { 1_000_000 } else { 20 };
            let start = Instant::now();
            for _ in 0..iterations {
                if shared {
                    std::hint::black_box(ColorConverter::new());
                } else {
                    std::hint::black_box(ColorConverter::build_transfer_table());
                }
            }
            eprintln!(
                "trial={trial} shared={shared} iterations={iterations} ns_per_setup={:.3}",
                start.elapsed().as_secs_f64() * 1e9 / f64::from(iterations)
            );
        }
    }
}

#[test]
fn direct_conversion_preserves_padding_and_checks_all_planes_before_writing() {
    let input = Frame {
        width: 6,
        height: 4,
        rgba: (0..96).map(|n| (n * 43) as u8).collect(),
    };
    let converter = ColorConverter::new();
    let reference = converter.convert(&input).unwrap();
    let (mut y, mut u, mut v) = (vec![7; 40], vec![7; 10], vec![7; 12]);
    converter
        .convert_into(
            &input,
            [&mut y, &mut u, &mut v],
            [10, 5, 6],
            &AtomicBool::new(false),
        )
        .unwrap();
    for row in 0..4 {
        assert_eq!(
            &y[row * 10..row * 10 + 6],
            &reference.y[row * 6..row * 6 + 6]
        );
        assert_eq!(&y[row * 10 + 6..row * 10 + 10], &[7; 4]);
    }
    for row in 0..2 {
        assert_eq!(&u[row * 5..row * 5 + 3], &reference.u[row * 3..row * 3 + 3]);
        assert_eq!(&v[row * 6..row * 6 + 3], &reference.v[row * 3..row * 3 + 3]);
        assert_eq!(&u[row * 5 + 3..row * 5 + 5], &[7; 2]);
        assert_eq!(&v[row * 6 + 3..row * 6 + 6], &[7; 3]);
    }
    let (mut y, mut u, mut v) = (vec![9; 24], vec![9; 6], vec![9; 5]);
    assert!(
        converter
            .convert_into(
                &input,
                [&mut y, &mut u, &mut v],
                [6, 3, 3],
                &AtomicBool::new(false)
            )
            .is_err()
    );
    assert!(y.iter().chain(&u).chain(&v).all(|&value| value == 9));
    // A cancelled conversion fails before touching any encoder-visible pixels.
    let mut v = vec![9; 6];
    assert!(matches!(
        converter.convert_into(
            &input,
            [&mut y, &mut u, &mut v],
            [6, 3, 3],
            &AtomicBool::new(true)
        ),
        Err(MediaError::Cancelled)
    ));
    assert!(y.iter().chain(&u).chain(&v).all(|&value| value == 9));
}

#[test]
fn legacy_source_statistics_deserialize_with_zero_render_diagnostics() {
    let legacy: FrameSourceStats = serde_json::from_str(
        r#"{"frames_requested":3,"cache_hits":2,"cache_misses":1,"identity":null}"#,
    )
    .unwrap();
    assert_eq!(legacy.frames_requested, 3);
    assert_eq!(legacy.rendered_output_frames, 0);
    assert_eq!(legacy.temporal_samples_rendered, 0);
    assert_eq!(legacy.gpu_readbacks, 0);
    assert_eq!(legacy.max_temporal_buffer_bytes, 0);
    assert_eq!(legacy.max_prepared_metadata_bytes, 0);
    assert_eq!(legacy.renderer_peak_admitted_gpu_bytes, 0);
}

#[test]
fn rec709_range_alpha_and_transfer_are_explicit() {
    // Neutral colors test transfer and limited range independently of the encoder.
    let converter = ColorConverter::new();
    let make = |pixel: [u8; 4]| Frame {
        width: 2,
        height: 2,
        rgba: pixel.repeat(4),
    };
    let black = converter.convert(&make([0, 0, 0, 255])).unwrap();
    let white = converter.convert(&make([255, 255, 255, 255])).unwrap();
    let clear = converter.convert(&make([255, 255, 255, 0])).unwrap();
    let gray = converter.convert(&make([128, 128, 128, 255])).unwrap();
    assert_eq!(black.y, [16; 4]);
    assert_eq!(white.y, [235; 4]);
    assert_eq!(clear.y, black.y);
    assert_eq!(white.u, [128]);
    assert_eq!(white.v, [128]);
    assert!(gray.y[0] >= 114 && gray.y[0] <= 117);
    let red = converter.convert(&make([255, 0, 0, 255])).unwrap();
    assert_eq!(red.y, [63; 4]);
    assert_eq!(red.u, [102]);
    assert_eq!(red.v, [240]);
}

#[test]
fn colorbars_preserve_rec709_primaries_and_planar_chroma_rows() {
    // Eight original 100% RGB bars have fixed BT.709 limited-range reference codes.
    let bars = [
        [255, 255, 255, 255],
        [255, 255, 0, 255],
        [0, 255, 255, 255],
        [0, 255, 0, 255],
        [255, 0, 255, 255],
        [255, 0, 0, 255],
        [0, 0, 255, 255],
        [0, 0, 0, 255],
    ];
    let expected_y = [235, 219, 188, 173, 78, 63, 32, 16];
    let expected_u = [128, 16, 154, 42, 214, 102, 240, 128];
    let expected_v = [128, 138, 16, 26, 230, 240, 118, 128];
    let mut rgba = Vec::new();
    for row in 0..4 {
        for column in 0..16 {
            let bar = if row < 2 { column / 2 } else { 7 - column / 2 };
            rgba.extend_from_slice(&bars[bar]);
        }
    }
    let converted = ColorConverter::new()
        .convert(&Frame {
            width: 16,
            height: 4,
            rgba,
        })
        .unwrap();
    assert_eq!(converted.y.len(), 64);
    assert_eq!(converted.u.len(), 16);
    assert_eq!(converted.v.len(), 16);
    for row in 0..4 {
        for column in 0..16 {
            let bar = if row < 2 { column / 2 } else { 7 - column / 2 };
            assert_eq!(converted.y[row * 16 + column], expected_y[bar]);
        }
    }
    for row in 0..2 {
        for column in 0..8 {
            let bar = if row == 0 { column } else { 7 - column };
            assert_eq!(converted.u[row * 8 + column], expected_u[bar]);
            assert_eq!(converted.v[row * 8 + column], expected_v[bar]);
        }
    }
    // A mixed 2x2 cell verifies that subsampling averages all four chroma values.
    let mixed = Frame {
        width: 2,
        height: 2,
        rgba: vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ],
    };
    let converted = ColorConverter::new().convert(&mixed).unwrap();
    assert_eq!(converted.y, [63, 173, 32, 235]);
    assert_eq!(converted.u, [128]);
    assert_eq!(converted.v, [128]);
}

#[test]
fn mixed_alpha_420_matches_independent_f64_color_oracle() {
    // Every alpha value appears, with independently varying RGB values in
    // each 2x2 cell so this checks both linear-light matting and chroma averaging.
    let mut state = 0x1267_abcd_u32;
    let mut rgba = Vec::with_capacity(256 * 256 * 4);
    for alpha in 0..=255_u8 {
        for _ in 0..256 {
            let mut next = || {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 24) as u8
            };
            rgba.extend_from_slice(&[next(), next(), next(), alpha]);
        }
    }
    let frame = Frame {
        width: 256,
        height: 256,
        rgba,
    };
    let result = ColorConverter::new().convert(&frame).unwrap();
    let reference = |channel: u8, alpha: u8| {
        let encoded = f64::from(channel) / 255.0;
        let linear = if encoded <= 0.04045 {
            encoded / 12.92
        } else {
            ((encoded + 0.055) / 1.055).powf(2.4)
        } * f64::from(alpha)
            / 255.0;
        if linear < 0.018 {
            4.5 * linear
        } else {
            1.099 * linear.powf(0.45) - 0.099
        }
    };
    let mut differing = [0usize; 3];
    for row in (0..256usize).step_by(2) {
        for col in (0..256usize).step_by(2) {
            let mut cb = 0.0;
            let mut cr = 0.0;
            for dy in 0..2 {
                for dx in 0..2 {
                    let pixel = (row + dy) * 256 + col + dx;
                    let rgba = &frame.rgba[pixel * 4..pixel * 4 + 4];
                    let r = reference(rgba[0], rgba[3]);
                    let g = reference(rgba[1], rgba[3]);
                    let b = reference(rgba[2], rgba[3]);
                    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                    let expected = (16.0 + 219.0 * y).round().clamp(16.0, 235.0) as u8;
                    let error = result.y[pixel].abs_diff(expected);
                    assert!(
                        error <= 1,
                        "Y at {pixel}: {} vs {expected}",
                        result.y[pixel]
                    );
                    differing[0] += usize::from(error != 0);
                    cb += (b - y) / 1.8556;
                    cr += (r - y) / 1.5748;
                }
            }
            let index = (row / 2) * 128 + col / 2;
            for (channel, (plane, expected)) in [
                (result.u[index], 128.0 + 56.0 * cb),
                (result.v[index], 128.0 + 56.0 * cr),
            ]
            .into_iter()
            .enumerate()
            {
                let expected = expected.round().clamp(16.0, 240.0) as u8;
                let error = plane.abs_diff(expected);
                assert!(error <= 1, "chroma at {index}: {plane} vs {expected}");
                differing[channel + 1] += usize::from(error != 0);
            }
        }
    }
    // Negative control: treating half-transparent white as encoded-space
    // 50% gray differs materially from flattening in linear light.
    let correct = reference(255, 128);
    assert!((correct - 0.5).abs() > 0.1);
    eprintln!("f64 oracle differing Y/U/V codes: {differing:?}");
}

#[test]
fn rendered_float_transparency_flattens_in_linear_light() {
    // Half-red over quarter-blue has alpha .625, then mats to linear RGB (.5,0,.125).
    let folder = test_folder();
    let mut scene = tiny_scene(1, FrameRate::new(60, 1).unwrap());
    scene.background = [0.0, 0.0, 1.0, 0.25];
    scene.layers.push(rve_scene::Layer {
        // This color oracle uses a static layer without an audio driver.
        audio_driver: None,
        clip_clock: None,
        text_layout: None,
        sampling: None,
        depth: None,
        text_motion: None,
        karaoke: None,
        rig_attachment: None,
        rig_playback: None,
        backdrop: None,
        geometry: None,
        id: "red".into(),
        content: rve_scene::Content::Rect {
            width: 32.0,
            height: 32.0,
            radius: 0.0,
        },
        color: [1.0, 0.0, 0.0, 0.5],
        transform: rve_scene::Transform::default(),
        animations: vec![],
        start_frame: 0,
        end_frame: None,
        gradient: None,
        mask: None,
        effects: vec![],
        timeline: None,
        motion_path: None,
    });
    let mut renderer = Renderer::new(&scene, &folder).unwrap();
    let frame = renderer.render(&scene, 0).unwrap();
    let center = 16 * 32 + 16;
    let observed_alpha = f64::from(frame.rgba[center * 4 + 3]) / 255.0;
    let expected_alpha = 0.5 + 0.25 * (1.0 - 0.5);
    assert!((observed_alpha - expected_alpha).abs() <= 0.5 / 255.0);
    // Evaluate the transfer analytically from the original scene floats, before byte rounding.
    let transfer = |linear: f64| {
        if linear < 0.018 {
            4.5 * linear
        } else {
            1.099 * linear.powf(0.45) - 0.099
        }
    };
    let red = transfer(0.5);
    let blue = transfer(0.125);
    let luma = 0.2126 * red + 0.0722 * blue;
    let expected_y = (16.0 + 219.0 * luma).round();
    let expected_u = (128.0 + 224.0 * (blue - luma) / 1.8556).round();
    let expected_v = (128.0 + 224.0 * (red - luma) / 1.5748).round();
    let converted = ColorConverter::new().convert(&frame).unwrap();
    let chroma_center = 8 * 16 + 8;
    // Straight-RGBA storage introduces one quantization step before final limited-range rounding.
    assert!((f64::from(converted.y[center]) - expected_y).abs() <= 1.0);
    assert!((f64::from(converted.u[chroma_center]) - expected_u).abs() <= 1.0);
    assert!((f64::from(converted.v[chroma_center]) - expected_v).abs() <= 1.0);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn staging_cleanup_and_no_clobber_are_enforced() {
    // All fixtures live beneath the SSD workspace temporary directory.
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "media-stage-{}-{}",
            std::process::id(),
            TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
    fs::create_dir_all(&folder).unwrap();
    let destination = folder.join("movie.mp4");
    let temporary;
    {
        let mut staged = StagedOutput::new(&destination).unwrap();
        temporary = staged.path.clone();
        staged.file.write_all(b"data").unwrap();
        assert!(
            staged
                .publish(&destination, &AtomicBool::new(true))
                .is_err()
        );
    }
    assert!(!temporary.exists());
    assert!(!destination.exists());
    let staged = StagedOutput::new(&destination).unwrap();
    fs::write(&destination, b"existing").unwrap();
    assert!(
        staged
            .publish(&destination, &AtomicBool::new(false))
            .is_err()
    );
    assert_eq!(fs::read(&destination).unwrap(), b"existing");
    drop(staged);
    fs::remove_dir_all(folder).unwrap();
}

fn test_folder() -> PathBuf {
    // Test artifacts use the same SSD mount as the project and are always cleaned up.
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "media-export-{}-{}",
            std::process::id(),
            TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
    fs::create_dir_all(&folder).unwrap();
    folder
}

fn tiny_scene(frames: u64, fps: FrameRate) -> Scene {
    // An original solid frame isolates encoder/container timing from animation complexity.
    Scene {
        authoring: None,
        authoring_instances: vec![],
        schema_version: 1,
        name: "media timing test".into(),
        width: 32,
        height: 32,
        fps,
        duration_frames: frames,
        seed: 0,
        background: [0.2, 0.3, 0.4, 1.0],
        fonts: vec![],
        // Legacy scene fixtures inherit the default font scope.
        font_scope: None,
        assets: vec![],
        audio: None,
        camera: None,
        rig: None,
        output: None,
        compositions: vec![],
        layers: vec![],
    }
}

#[test]
fn tile_tuning_preserves_defaults_and_both_export_paths() {
    struct Pattern {
        calls: u64,
    }
    impl FrameSource for Pattern {
        fn frame(&mut self, scene: &Scene, index: u64) -> Result<Frame, MediaError> {
            self.calls += 1;
            let mut rgba = vec![0; scene.width as usize * scene.height as usize * 4];
            for (pixel, color) in rgba.chunks_exact_mut(4).enumerate() {
                let x = pixel % scene.width as usize;
                let y = pixel / scene.width as usize;
                color.copy_from_slice(&[
                    (x as u8).wrapping_add(index as u8 * 31),
                    y as u8,
                    ((x ^ y) as u8).wrapping_add(index as u8 * 17),
                    255,
                ]);
            }
            Ok(Frame {
                width: scene.width,
                height: scene.height,
                rgba,
            })
        }
    }
    let folder = test_folder();
    let mut scene = tiny_scene(4, FrameRate::new(30_000, 1001).unwrap());
    scene.width = 256;
    scene.height = 256;
    // Keep the established four-field struct literal usable by downstream Rust callers.
    let options = ExportOptions {
        speed: 10,
        quantizer: 120,
        threads: 4,
        fragment_frames: 2,
    };
    let cancel = AtomicBool::new(false);
    let default = ExportTuning::default();
    let tiles = default.with_tile_target(4).unwrap();
    for invalid in [1, 3, 5, 9, usize::MAX] {
        assert!(default.with_tile_target(invalid).is_err());
    }
    for valid in [0, 2, 4, 8] {
        assert_eq!(
            default.with_tile_target(valid).unwrap().requested_tiles(),
            valid
        );
    }
    let legacy = folder.join("legacy.mp4");
    let unchanged = folder.join("default.mp4");
    export_mp4_with_source(
        &scene,
        &mut Pattern { calls: 0 },
        &legacy,
        &options,
        &cancel,
        |_| {},
    )
    .unwrap();
    export_mp4_with_source_tuned(
        &scene,
        &mut Pattern { calls: 0 },
        &unchanged,
        &options,
        &default,
        &cancel,
        |_| {},
    )
    .unwrap();
    assert_eq!(fs::read(&legacy).unwrap(), fs::read(&unchanged).unwrap());
    let serial = folder.join("serial.mp4");
    let parallel = folder.join("pipeline.mp4");
    let stats = export_mp4_with_source_tuned(
        &scene,
        &mut Pattern { calls: 0 },
        &serial,
        &options,
        &tiles,
        &cancel,
        |_| {},
    )
    .unwrap();
    export_mp4_with_source_pipelined_tuned(
        &scene,
        &mut Pattern { calls: 0 },
        &parallel,
        &options,
        &tiles,
        &cancel,
        |_| {},
    )
    .unwrap();
    assert_eq!(stats.frames_encoded, 4);
    assert_eq!(fs::read(&serial).unwrap(), fs::read(&parallel).unwrap());
    assert_ne!(fs::read(&legacy).unwrap(), fs::read(&serial).unwrap());
    // Context recreation must retain the same explicit tile request in both paths.
    let rollover = folder.join("rollover.mp4");
    let rollover_pipeline = folder.join("rollover-pipeline.mp4");
    export_mp4_with_source_context_limit_tuned(
        &scene,
        &mut Pattern { calls: 0 },
        &rollover,
        &options,
        &tiles,
        None,
        &cancel,
        |_| {},
        2,
    )
    .unwrap()
    .publish(&rollover, &cancel)
    .unwrap();
    pipeline::export_mp4_with_source_pipelined_context_limit_tuned(
        &scene,
        &mut Pattern { calls: 0 },
        &rollover_pipeline,
        &options,
        &tiles,
        None,
        &cancel,
        |_| {},
        2,
    )
    .unwrap();
    assert_eq!(
        fs::read(&rollover).unwrap(),
        fs::read(&rollover_pipeline).unwrap()
    );
    let count = fs::read_dir(&folder).unwrap().count();
    // Defense in depth rejects even an invalid private representation before source work/staging.
    let invalid = ExportTuning {
        requested_tiles: 3,
        ..Default::default()
    };
    for pipeline in [false, true] {
        let mut source = Pattern { calls: 0 };
        let output = folder.join("invalid.mp4");
        let result = if pipeline {
            export_mp4_with_source_pipelined_tuned(
                &scene,
                &mut source,
                &output,
                &options,
                &invalid,
                &cancel,
                |_| {},
            )
        } else {
            export_mp4_with_source_tuned(
                &scene,
                &mut source,
                &output,
                &options,
                &invalid,
                &cancel,
                |_| {},
            )
        };
        assert!(matches!(result, Err(MediaError::Configuration(_))));
        assert_eq!(source.calls, 0);
        assert!(!output.exists());
    }
    let cancelled = AtomicBool::new(false);
    let output = folder.join("cancelled.mp4");
    assert!(matches!(
        export_mp4_with_source_pipelined_tuned(
            &scene,
            &mut Pattern { calls: 0 },
            &output,
            &options,
            &tiles,
            &cancelled,
            |event| {
                if event.frames_encoded == 2 {
                    cancelled.store(true, Ordering::Release);
                }
            }
        ),
        Err(MediaError::Cancelled)
    ));
    assert!(!output.exists());
    assert_eq!(fs::read_dir(&folder).unwrap().count(), count);
    fs::remove_dir_all(folder).unwrap();
}

fn boxes(mut bytes: &[u8]) -> Vec<([u8; 4], &[u8])> {
    // This independent strict walker checks size boundaries rather than substring matches.
    let mut result = Vec::new();
    while !bytes.is_empty() {
        assert!(bytes.len() >= 8);
        let size = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
        assert!(size >= 8 && size <= bytes.len());
        result.push((bytes[4..8].try_into().unwrap(), &bytes[8..size]));
        bytes = &bytes[size..];
    }
    result
}

#[test]
fn frame_range_preserves_source_clock_and_rebases_serial_and_pipeline_movies() {
    struct IndexedSource {
        calls: Vec<u64>,
        expected_scene: *const Scene,
    }
    impl FrameSource for IndexedSource {
        fn frame(&mut self, scene: &Scene, index: u64) -> Result<Frame, MediaError> {
            assert!(std::ptr::eq(scene, self.expected_scene));
            self.calls.push(index);
            let color = (index as u8).wrapping_mul(27);
            Ok(Frame {
                width: scene.width,
                height: scene.height,
                rgba: [color, 255 - color, color / 2, 255]
                    .repeat(scene.width as usize * scene.height as usize),
            })
        }
    }
    let folder = test_folder();
    let scene = tiny_scene(9, FrameRate::new(30_000, 1001).unwrap());
    let options = ExportOptions {
        threads: 1,
        fragment_frames: 2,
        ..Default::default()
    };
    let cancel = AtomicBool::new(false);
    let tuning = ExportTuning::default()
        .with_frame_range(3, 7)
        .unwrap()
        .with_tile_target(2)
        .unwrap()
        .with_tile_target(0)
        .unwrap();
    assert_eq!(tuning.requested_frame_range(), Some(3..7));
    assert_eq!(tuning.frame_range(scene.duration_frames).unwrap(), 3..7);
    assert!(ExportTuning::default().with_frame_range(3, 3).is_err());
    assert!(
        ExportTuning::default()
            .with_frame_range(9, 10)
            .unwrap()
            .frame_range(scene.duration_frames)
            .is_err()
    );
    let mut output_bytes = Vec::new();
    // Compare both execution modes and both container types, with context rollover.
    for pcm in [
        None,
        Some(PcmAudio {
            sample_rate: 48_000,
            channels: 2,
            samples: vec![0; 2 * 6406],
        }),
    ] {
        let mut variants = Vec::new();
        for pipeline in [false, true] {
            let mut source = IndexedSource {
                calls: Vec::new(),
                expected_scene: &scene,
            };
            let path = folder.join(format!("range-{}-{}.mp4", pcm.is_some(), pipeline));
            let mut events = Vec::new();
            let progress = |p: ExportProgress| events.push((p.frames_encoded, p.total_frames));
            let stats = if pipeline {
                pipeline::export_mp4_with_source_pipelined_context_limit_tuned(
                    &scene,
                    &mut source,
                    &path,
                    &options,
                    &tuning,
                    pcm.as_ref(),
                    &cancel,
                    progress,
                    2,
                )
                .unwrap()
            } else {
                export_mp4_with_source_context_limit_tuned(
                    &scene,
                    &mut source,
                    &path,
                    &options,
                    &tuning,
                    pcm.as_ref(),
                    &cancel,
                    progress,
                    2,
                )
                .unwrap()
                .publish(&path, &cancel)
                .unwrap()
            };
            assert_eq!(source.calls, vec![3, 4, 5, 6]);
            assert_eq!((stats.frames_submitted, stats.frames_encoded), (4, 4));
            assert_eq!(events, (0..=4).map(|n| (n, 4)).collect::<Vec<_>>());
            variants.push(fs::read(path).unwrap());
        }
        assert_eq!(variants[0], variants[1]);
        output_bytes.push(variants.remove(0));
    }
    // Walk movie fragment timestamps independently of encoder progress callbacks.
    let mut frame = 0_u64;
    for (_, moof) in boxes(&output_bytes[0])
        .iter()
        .filter(|(kind, _)| kind == b"moof")
    {
        let children = boxes(moof);
        let traf = boxes(children.iter().find(|(kind, _)| kind == b"traf").unwrap().1);
        let tfdt = traf.iter().find(|(kind, _)| kind == b"tfdt").unwrap().1;
        assert_eq!(
            u64::from_be_bytes(tfdt[4..12].try_into().unwrap()),
            frame * 1001
        );
        let trun = traf.iter().find(|(kind, _)| kind == b"trun").unwrap().1;
        for sample in trun[12..].chunks_exact(16) {
            assert_eq!(u32::from_be_bytes(sample[..4].try_into().unwrap()), 1001);
            frame += 1;
        }
    }
    assert_eq!(frame, 4);
    // Invalid bounds and cropped PCM fail before frame requests or output staging.
    for pipeline in [false, true] {
        let mut source = IndexedSource {
            calls: Vec::new(),
            expected_scene: &scene,
        };
        let path = folder.join(format!("invalid-{pipeline}.mp4"));
        let invalid = ExportTuning::default().with_frame_range(3, 10).unwrap();
        let bad = PcmAudio {
            sample_rate: 48_000,
            channels: 2,
            samples: vec![0; 2 * 6405],
        };
        for (selected, audio) in [(&invalid, None), (&tuning, Some(&bad))] {
            let result = if pipeline {
                pipeline::export_mp4_with_source_pipelined_context_limit_tuned(
                    &scene,
                    &mut source,
                    &path,
                    &options,
                    selected,
                    audio,
                    &cancel,
                    |_| {},
                    2,
                )
            } else {
                export_mp4_with_source_context_limit_tuned(
                    &scene,
                    &mut source,
                    &path,
                    &options,
                    selected,
                    audio,
                    &cancel,
                    |_| {},
                    2,
                )
                .and_then(|pending| pending.publish(&path, &cancel))
            };
            assert!(matches!(result, Err(MediaError::Configuration(_))));
            assert!(source.calls.is_empty());
            assert!(!path.exists());
        }
    }
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn encoder_context_rollover_keeps_global_ticks_keyframes_and_pipeline_bytes() {
    struct Flashes;
    impl FrameSource for Flashes {
        fn frame(&mut self, scene: &Scene, index: u64) -> Result<Frame, MediaError> {
            let value = if index.is_multiple_of(3) { 255 } else { 0 };
            Ok(Frame {
                width: scene.width,
                height: scene.height,
                rgba: [value, value, value, 255]
                    .repeat(scene.width as usize * scene.height as usize),
            })
        }
    }
    let folder = test_folder();
    let mut scene = tiny_scene(8, FrameRate::new(30_000, 1001).unwrap());
    let options = ExportOptions {
        threads: 1,
        fragment_frames: 2,
        ..Default::default()
    };
    let cancel = AtomicBool::new(false);
    // Retain normal-context controls for independent decoder size support.
    let control = folder.join("normal-32.mp4");
    export_mp4_with_source(&scene, &mut Flashes, &control, &options, &cancel, |_| {}).unwrap();
    scene.width = 64;
    scene.height = 64;
    let control = folder.join("normal-64.mp4");
    export_mp4_with_source(&scene, &mut Flashes, &control, &options, &cancel, |_| {}).unwrap();
    for limit in [1, 3] {
        let serial = folder.join(format!("serial-{limit}.mp4"));
        let parallel = folder.join(format!("pipeline-{limit}.mp4"));
        let mut events = Vec::new();
        let stats = export_mp4_with_source_context_limit(
            &scene,
            &mut Flashes,
            &serial,
            &options,
            &cancel,
            |event| events.push(event.frames_encoded),
            limit,
        )
        .unwrap()
        .publish(&serial, &cancel)
        .unwrap();
        assert_eq!((stats.frames_submitted, stats.frames_encoded), (8, 8));
        assert_eq!(events, (0..=8).collect::<Vec<_>>());
        let mut pipeline_events = Vec::new();
        pipeline::export_mp4_with_source_pipelined_context_limit(
            &scene,
            &mut Flashes,
            &parallel,
            &options,
            &cancel,
            |event| pipeline_events.push(event.frames_encoded),
            limit,
        )
        .unwrap();
        assert_eq!(pipeline_events, (0..=8).collect::<Vec<_>>());
        let bytes = fs::read(&serial).unwrap();
        assert_eq!(bytes, fs::read(&parallel).unwrap());
        let mut frame = 0u64;
        let top = boxes(&bytes);
        assert_eq!(top.iter().filter(|(kind, _)| kind == b"moov").count(), 1);
        for (_, moof) in top.iter().filter(|(kind, _)| kind == b"moof") {
            let children = boxes(moof);
            let traf = boxes(children.iter().find(|(kind, _)| kind == b"traf").unwrap().1);
            let tfdt = traf.iter().find(|(kind, _)| kind == b"tfdt").unwrap().1;
            assert_eq!(
                u64::from_be_bytes(tfdt[4..12].try_into().unwrap()),
                frame * 1001
            );
            let trun = traf.iter().find(|(kind, _)| kind == b"trun").unwrap().1;
            for sample in trun[12..].chunks_exact(16) {
                assert_eq!(u32::from_be_bytes(sample[..4].try_into().unwrap()), 1001);
                assert_eq!(&sample[12..16], &[0; 4]);
                if frame.is_multiple_of(limit) {
                    // Every context starts at an independently decodable keyframe.
                    assert_eq!(
                        u32::from_be_bytes(sample[8..12].try_into().unwrap()) & 0x10000,
                        0
                    );
                }
                frame += 1;
            }
        }
        assert_eq!(frame, 8);
        let cancelled = folder.join(format!("cancelled-{limit}.mp4"));
        let flag = AtomicBool::new(false);
        let result = export_mp4_with_source_context_limit(
            &scene,
            &mut Flashes,
            &cancelled,
            &options,
            &flag,
            |event| {
                if event.frames_encoded == limit {
                    flag.store(true, Ordering::Release);
                }
            },
            limit,
        )
        .and_then(|pending| pending.publish(&cancelled, &flag));
        assert!(matches!(result, Err(MediaError::Cancelled)));
        assert!(!cancelled.exists());
        let pipeline_cancelled = folder.join(format!("pipeline-cancelled-{limit}.mp4"));
        let flag = AtomicBool::new(false);
        let result = pipeline::export_mp4_with_source_pipelined_context_limit(
            &scene,
            &mut Flashes,
            &pipeline_cancelled,
            &options,
            &flag,
            |event| {
                if event.frames_encoded == limit {
                    flag.store(true, Ordering::Release);
                }
            },
            limit,
        );
        assert!(matches!(result, Err(MediaError::Cancelled)));
        assert!(!pipeline_cancelled.exists());
    }
    // Retention is a development-only route to independent decoder verification.
    if std::env::var_os("RVE_KEEP_ROLLOVER_TEST").is_some() {
        eprintln!("rollover evidence: {}", folder.display());
    } else {
        fs::remove_dir_all(folder).unwrap();
    }
}

#[test]
fn rollover_preserves_colored_alpha_content_in_both_export_paths() {
    struct Quadrants;
    impl FrameSource for Quadrants {
        fn frame(&mut self, scene: &Scene, index: u64) -> Result<Frame, MediaError> {
            // Rotate opaque and translucent primaries across each context boundary.
            let palette = [
                [255, 0, 0, 255],
                [0, 255, 0, 128],
                [0, 0, 255, 64],
                [255, 255, 255, 0],
            ];
            let mut rgba = Vec::with_capacity((scene.width * scene.height * 4) as usize);
            for y in 0..scene.height {
                for x in 0..scene.width {
                    let quadrant = usize::from(y >= 32) * 2 + usize::from(x >= 32);
                    rgba.extend_from_slice(&palette[(quadrant + index as usize) % 4]);
                }
            }
            Ok(Frame {
                width: scene.width,
                height: scene.height,
                rgba,
            })
        }
    }
    let folder = test_folder();
    let mut scene = tiny_scene(8, FrameRate::new(30_000, 1001).unwrap());
    scene.width = 64;
    scene.height = 64;
    let options = ExportOptions {
        quantizer: 0,
        threads: 1,
        fragment_frames: 2,
        ..Default::default()
    };
    let cancel = AtomicBool::new(false);
    for limit in [1, 3] {
        let serial = folder.join(format!("color-serial-{limit}.mp4"));
        let pipeline = folder.join(format!("color-pipeline-{limit}.mp4"));
        let stats = export_mp4_with_source_context_limit(
            &scene,
            &mut Quadrants,
            &serial,
            &options,
            &cancel,
            |_| {},
            limit,
        )
        .unwrap()
        .publish(&serial, &cancel)
        .unwrap();
        assert_eq!(stats.frames_encoded, 8);
        pipeline::export_mp4_with_source_pipelined_context_limit(
            &scene,
            &mut Quadrants,
            &pipeline,
            &options,
            &cancel,
            |_| {},
            limit,
        )
        .unwrap();
        assert_eq!(fs::read(&serial).unwrap(), fs::read(&pipeline).unwrap());
    }
    // Retain exact media for the independent decoded-YUV evidence oracle.
    if std::env::var_os("RVE_KEEP_COLOR_ROLLOVER_TEST").is_some() {
        eprintln!("color rollover evidence: {}", folder.display());
    } else {
        fs::remove_dir_all(folder).unwrap();
    }
}

#[test]
fn rollover_admission_retains_tick_and_fragment_counter_bounds() {
    let options = ExportOptions::default();
    // Duration is no longer restricted by a single rav1e context's counter.
    let scene = tiny_scene(
        MAX_ENCODER_CONTEXT_FRAMES + 2,
        FrameRate::new(30, 1).unwrap(),
    );
    assert!(validate_export(&scene, &options).is_ok());
    let overflow = tiny_scene(u64::MAX, FrameRate::new(1, 2).unwrap());
    assert!(matches!(
        validate_export(&overflow, &options),
        Err(MediaError::Overflow)
    ));
    let folder = test_folder();
    let mut file = File::create(folder.join("counter-check")).unwrap();
    let mut muxer = FragmentedMuxer::new(FragmentConfig::new(32, 32, 30)).unwrap();
    let mut fragments = u64::from(u32::MAX) - 1;
    assert!(matches!(
        flush_fragment(&mut muxer, &mut file, &mut fragments),
        Err(MediaError::Container(_))
    ));
    assert_eq!(fragments, u64::from(u32::MAX) - 1);
    assert_eq!(file.metadata().unwrap().len(), 0);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn generic_source_preserves_bitstream_and_checks_contract_before_conversion() {
    struct Source {
        renderer: Renderer,
        calls: u64,
        invalid: bool,
    }
    impl FrameSource for Source {
        fn frame(&mut self, scene: &Scene, index: u64) -> Result<Frame, MediaError> {
            self.calls += 1;
            let mut frame = self
                .renderer
                .render(scene, index)
                .map_err(|error| MediaError::Render(error.to_string()))?;
            if self.invalid {
                frame.width -= 1;
            }
            Ok(frame)
        }
        fn source_stats(&self) -> FrameSourceStats {
            FrameSourceStats {
                frames_requested: self.calls,
                ..FrameSourceStats::default()
            }
        }
    }
    let folder = test_folder();
    let scene = tiny_scene(3, FrameRate::new(60_000, 1001).unwrap());
    let options = ExportOptions {
        threads: 1,
        fragment_frames: 2,
        ..ExportOptions::default()
    };
    let mut original = Renderer::new(&scene, &folder).unwrap();
    let original_path = folder.join("wrapper.mp4");
    export_mp4(
        &scene,
        &mut original,
        &original_path,
        &options,
        &AtomicBool::new(false),
        |_| {},
    )
    .unwrap();
    let mut source = Source {
        renderer: Renderer::new(&scene, &folder).unwrap(),
        calls: 0,
        invalid: false,
    };
    let generic_path = folder.join("source.mp4");
    let stats = export_mp4_with_source(
        &scene,
        &mut source,
        &generic_path,
        &options,
        &AtomicBool::new(false),
        |_| {},
    )
    .unwrap();
    assert_eq!(stats.frames_encoded, 3);
    assert_eq!(stats.source.frames_requested, 3);
    assert!(
        fs::read(original_path).unwrap() == fs::read(generic_path).unwrap(),
        "same pixels/settings must preserve the complete AV1/MP4 bytes"
    );
    let cancel = AtomicBool::new(false);
    source.calls = 0;
    let cancelled = folder.join("cancelled-source.mp4");
    assert!(matches!(
        export_mp4_with_source(&scene, &mut source, &cancelled, &options, &cancel, |_| {
            cancel.store(true, Ordering::Release)
        }),
        Err(MediaError::Cancelled)
    ));
    assert_eq!(
        source.calls, 0,
        "progress-zero cancellation must precede the first source access"
    );
    assert!(!cancelled.exists());
    source.invalid = true;
    let invalid = folder.join("invalid-source.mp4");
    assert!(matches!(
        export_mp4_with_source(
            &scene,
            &mut source,
            &invalid,
            &options,
            &AtomicBool::new(false),
            |_| {}
        ),
        Err(MediaError::Render(_))
    ));
    assert!(!invalid.exists());
    assert_eq!(
        fs::read_dir(&folder).unwrap().count(),
        2,
        "failed/cancelled sources must clean staging files"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn encoded_short_movies_preserve_every_fractional_tick() {
    // Actual rav1e packets cover singleton, two-sample, odd and even final fragments.
    let folder = test_folder();
    for (frame_count, fragment_frames, fps) in [
        (1, 2, FrameRate::new(60, 1).unwrap()),
        (2, 2, FrameRate::new(60_000, 1_001).unwrap()),
        (3, 2, FrameRate::new(60_000, 1_001).unwrap()),
        (4, 1, FrameRate::new(60_000, 1_001).unwrap()),
    ] {
        let scene = tiny_scene(frame_count, fps);
        let mut renderer = Renderer::new(&scene, &folder).unwrap();
        let output = folder.join(format!("{frame_count}-{fragment_frames}.mp4"));
        let options = ExportOptions {
            threads: 1,
            fragment_frames,
            ..Default::default()
        };
        let stats = export_mp4(
            &scene,
            &mut renderer,
            &output,
            &options,
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        assert_eq!(stats.frames_submitted, frame_count);
        assert_eq!(stats.frames_encoded, frame_count);
        assert!(stats.max_in_flight_frames > 0 && stats.max_in_flight_frames <= frame_count);
        assert_eq!(
            stats.max_buffered_fragment_samples,
            (frame_count as usize).min(fragment_frames)
        );
        let stages = [
            stats.render_seconds,
            stats.pixel_conversion_seconds,
            stats.encoder_seconds,
            stats.mux_seconds,
        ];
        assert!(
            stages
                .iter()
                .all(|seconds| seconds.is_finite() && *seconds >= 0.0)
        );
        assert!(stages.iter().sum::<f64>() <= stats.elapsed_seconds + 0.000001);
        let data = fs::read(&output).unwrap();
        assert_eq!(stats.bytes_written, data.len() as u64);
        let top = boxes(&data);
        assert_eq!(top[0].0, *b"ftyp");
        assert_eq!(top[1].0, *b"moov");
        let moov = boxes(top[1].1);
        let trak = boxes(moov.iter().find(|(kind, _)| kind == b"trak").unwrap().1);
        let mdia = boxes(trak.iter().find(|(kind, _)| kind == b"mdia").unwrap().1);
        let mdhd = mdia.iter().find(|(kind, _)| kind == b"mdhd").unwrap().1;
        assert_eq!(mdhd[0], 0);
        assert_eq!(
            u32::from_be_bytes(mdhd[12..16].try_into().unwrap()),
            fps.numerator
        );
        let mut sample_count = 0_u64;
        let mut expected_base = 0_u64;
        for (_, moof) in top.iter().filter(|(kind, _)| kind == b"moof") {
            let children = boxes(moof);
            let traf = children.iter().find(|(kind, _)| kind == b"traf").unwrap().1;
            let children = boxes(traf);
            let tfdt = children.iter().find(|(kind, _)| kind == b"tfdt").unwrap().1;
            assert_eq!(tfdt[0], 1);
            let base = u64::from_be_bytes(tfdt[4..12].try_into().unwrap());
            assert_eq!(base, expected_base);
            let trun = children.iter().find(|(kind, _)| kind == b"trun").unwrap().1;
            assert_eq!(
                u32::from_be_bytes(trun[..4].try_into().unwrap()) & 0x00ff_ffff,
                0x000f01
            );
            let count = u32::from_be_bytes(trun[4..8].try_into().unwrap());
            assert_eq!(trun.len(), 12 + count as usize * 16);
            for sample in trun[12..].chunks_exact(16) {
                assert_eq!(
                    u32::from_be_bytes(sample[..4].try_into().unwrap()),
                    fps.denominator
                );
                assert!(u32::from_be_bytes(sample[4..8].try_into().unwrap()) > 0);
                assert_eq!(&sample[12..16], &[0; 4]);
            }
            sample_count += u64::from(count);
            expected_base += u64::from(count) * u64::from(fps.denominator);
        }
        assert_eq!(sample_count, frame_count);
        assert_eq!(expected_base, frame_count * u64::from(fps.denominator));
    }
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn cancelling_after_a_packet_removes_partial_and_final_outputs() {
    // Cancellation exercises a live encoder and an already-written MP4 init segment.
    let folder = test_folder();
    let scene = tiny_scene(4, FrameRate::new(60, 1).unwrap());
    let mut renderer = Renderer::new(&scene, &folder).unwrap();
    let cancel = AtomicBool::new(false);
    let output = folder.join("cancelled.mp4");
    let result = export_mp4(
        &scene,
        &mut renderer,
        &output,
        &ExportOptions {
            threads: 1,
            ..Default::default()
        },
        &cancel,
        |status| {
            if status.frames_encoded == 1 {
                cancel.store(true, Ordering::Release);
            }
        },
    );
    assert!(matches!(result, Err(MediaError::Cancelled)));
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn failed_publication_cleans_staging_without_replacing_a_racing_file() {
    // Simulate another writer creating the output while this encoder is running.
    let folder = test_folder();
    let scene = tiny_scene(1, FrameRate::new(60, 1).unwrap());
    let mut renderer = Renderer::new(&scene, &folder).unwrap();
    let output = folder.join("raced.mp4");
    let result = export_mp4(
        &scene,
        &mut renderer,
        &output,
        &ExportOptions {
            threads: 1,
            ..Default::default()
        },
        &AtomicBool::new(false),
        |status| {
            if status.frames_encoded == 1 {
                fs::write(&output, b"other writer").unwrap();
            }
        },
    );
    assert!(matches!(result, Err(MediaError::Io(_))));
    assert_eq!(fs::read(&output).unwrap(), b"other writer");
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    fs::remove_dir_all(folder).unwrap();
}
