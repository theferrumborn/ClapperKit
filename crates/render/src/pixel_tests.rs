//! Independent palette, held-clock and integer source-selection oracles.

use crate::Affine;
use crate::pixel::{PaletteEntry, PreparedPalette, StrictRasterMap, grid_source};
use rve_scene::{CycleDirection, EffectClock, FrameRate, FrameSample, PaletteCycle};

const BLACK: [u8; 4] = [0, 0, 0, 255];
const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const WHITE: [u8; 4] = [255, 255, 255, 255];

fn rate(numerator: u32, denominator: u32) -> FrameRate {
    FrameRate::new(numerator, denominator).unwrap()
}

fn cycle() -> PaletteCycle {
    PaletteCycle {
        start: 1,
        length: 3,
        rate_hz: rate(12, 1),
        phase_offset: 0,
        direction: CycleDirection::Forward,
        clock: EffectClock::Owner,
    }
}

fn codes(palette: &PreparedPalette) -> Vec<[u8; 4]> {
    palette
        .entries
        .iter()
        .map(|entry| entry.rgba.to_le_bytes())
        .collect()
}

fn prepare_cycle(
    config: &PaletteCycle,
    fps: FrameRate,
    owner: FrameSample,
    local: FrameSample,
) -> PreparedPalette {
    PreparedPalette::new(
        &[BLACK, RED, GREEN, BLUE, WHITE],
        Some(config),
        fps,
        owner,
        local,
    )
    .unwrap()
}

#[test]
fn palette_cycle_holds_full_fraction_then_wraps_with_unchanged_outside_entries() {
    let config = cycle();
    // Twelve drawings per second at 60 FPS advances once every five exact frame units.
    let cases = [
        (
            FrameSample::new(4, 63, 64).unwrap(),
            [BLACK, RED, GREEN, BLUE, WHITE],
        ),
        (FrameSample::integer(5), [BLACK, GREEN, BLUE, RED, WHITE]),
        (FrameSample::integer(10), [BLACK, BLUE, RED, GREEN, WHITE]),
        (FrameSample::integer(15), [BLACK, RED, GREEN, BLUE, WHITE]),
    ];
    // Deliberately seek out of order; no palette history may influence a later evaluation.
    for index in [2, 0, 3, 1, 0] {
        let (sample, expected) = cases[index];
        assert_eq!(
            codes(&prepare_cycle(&config, rate(60, 1), sample, sample)),
            expected
        );
    }
}

#[test]
fn reverse_cycle_offset_and_owner_or_local_clock_have_distinct_literal_permutations() {
    let mut config = cycle();
    config.direction = CycleDirection::Reverse;
    config.phase_offset = 1;
    let zero = FrameSample::integer(0);
    let five = FrameSample::integer(5);
    // At phase 0 reverse offset 1 is a backwards one-entry permutation.
    assert_eq!(
        codes(&prepare_cycle(&config, rate(60, 1), zero, zero)),
        [BLACK, BLUE, RED, GREEN, WHITE]
    );
    assert_eq!(
        codes(&prepare_cycle(&config, rate(60, 1), five, zero)),
        [BLACK, GREEN, BLUE, RED, WHITE]
    );
    config = cycle();
    let owner = FrameSample::integer(10);
    assert_eq!(
        codes(&prepare_cycle(&config, rate(60, 1), owner, five)),
        [BLACK, BLUE, RED, GREEN, WHITE]
    );
    config.clock = EffectClock::Layer;
    assert_eq!(
        codes(&prepare_cycle(&config, rate(60, 1), owner, five)),
        [BLACK, GREEN, BLUE, RED, WHITE]
    );
}

#[test]
fn ntsc_and_full_width_fractional_palette_clocks_reduce_before_narrowing() {
    let mut config = cycle();
    let thousand = FrameSample::integer(1000);
    // 1000*(1001/30000)*12 = 400.4, so held 400 is congruent to 1 modulo 3.
    assert_eq!(
        codes(&prepare_cycle(
            &config,
            rate(30_000, 1001),
            thousand,
            thousand
        )),
        [BLACK, GREEN, BLUE, RED, WHITE]
    );
    config.rate_hz = rate(u32::MAX, 1);
    let extreme = FrameSample::new(u64::MAX, 1, 2).unwrap();
    // ((2^64-1)+1/2)*(2^32-1), floored, is this integer; it exceeds u64.
    let expected = 79_228_162_495_817_593_517_686_915_072_u128;
    assert_eq!(
        rate(1, 1)
            .sample_ticks_floor_rational(extreme, config.rate_hz)
            .unwrap(),
        expected
    );
    assert_eq!(expected % 3, 1);
    assert_eq!(
        codes(&prepare_cycle(&config, rate(1, 1), extreme, extreme)),
        [BLACK, GREEN, BLUE, RED, WHITE]
    );
}

#[test]
fn high_frame_fraction_and_equivalent_cycle_states_keep_every_relevant_bit() {
    let config = cycle();
    let whole = (1_u64 << 53) + 3;
    // whole=9007199254740995; whole/5=1801439850948199, congruent to 1 modulo 3.
    let high = FrameSample::new(whole, 63, 64).unwrap();
    let palette = prepare_cycle(&config, rate(60, 1), high, high);
    assert_eq!(codes(&palette), [BLACK, GREEN, BLUE, RED, WHITE]);
    let low = FrameSample::integer(5);
    let equivalent = prepare_cycle(&config, rate(60, 1), low, low);
    assert_eq!(palette.gpu_bytes(), equivalent.gpu_bytes());
    let looped = FrameSample::integer(20);
    assert_eq!(
        equivalent.gpu_bytes(),
        prepare_cycle(&config, rate(60, 1), looped, looped).gpu_bytes()
    );
}

#[test]
fn quantization_classifies_against_base_palette_before_cycle_lookup() {
    let config = cycle();
    let at_zero = prepare_cycle(
        &config,
        rate(60, 1),
        FrameSample::integer(0),
        FrameSample::integer(0),
    );
    let at_five = prepare_cycle(
        &config,
        rate(60, 1),
        FrameSample::integer(5),
        FrameSample::integer(5),
    );
    for (source, index, original, cycled) in [
        ([1., 0., 0., 1.], 1, [1., 0., 0., 1.], [0., 1., 0., 1.]),
        ([0., 1., 0., 1.], 2, [0., 1., 0., 1.], [0., 0., 1., 1.]),
        ([0., 0., 1., 1.], 3, [0., 0., 1., 1.], [1., 0., 0., 1.]),
    ] {
        assert_eq!(at_zero.nearest(source).unwrap(), index);
        assert_eq!(at_five.nearest(source).unwrap(), index);
        assert_eq!(at_zero.quantize(source, None).unwrap(), original);
        assert_eq!(at_five.quantize(source, None).unwrap(), cycled);
    }
}

#[test]
fn explicit_q15_distance_ties_choose_the_first_declared_base_index() {
    // Inject integer candidates so this tie oracle does not depend on the sRGB lookup table.
    let palette = PreparedPalette {
        entries: vec![
            PaletteEntry {
                linear: [1., 0., 0., 1.],
                base_rgb15: [16_383, 0, 0],
                rgba: u32::from_le_bytes(RED),
            },
            PaletteEntry {
                linear: [0., 1., 0., 1.],
                base_rgb15: [16_385, 0, 0],
                rgba: u32::from_le_bytes(GREEN),
            },
        ],
    };
    // Half maps exactly to Q15=16384; both candidates have squared distance 1.
    assert_eq!(palette.nearest([0.5, 0., 0., 1.]).unwrap(), 0);
    assert_eq!(
        palette.quantize([0.5, 0., 0., 1.], None).unwrap(),
        [1., 0., 0., 1.]
    );
    assert_eq!(palette.nearest([1., 0., 0., 1.]).unwrap(), 1);
}

#[test]
fn quantizer_preserves_alpha_or_thresholds_at_equality_and_canonicalizes_zero() {
    let palette = PreparedPalette::new(
        &[BLACK, RED, GREEN, BLUE, WHITE],
        None,
        rate(60, 1),
        FrameSample::integer(0),
        FrameSample::integer(0),
    )
    .unwrap();
    let source = [0., 0., 0.25, 0.25];
    assert_eq!(palette.quantize(source, None).unwrap(), source);
    assert_eq!(
        palette.quantize(source, Some(0.25)).unwrap(),
        [0., 0., 1., 1.]
    );
    assert_eq!(palette.quantize(source, Some(0.5)).unwrap(), [0.; 4]);
    let below = f32::from_bits(0.25_f32.to_bits() - 1);
    assert_eq!(
        palette
            .quantize([0., 0., below, below], Some(0.25))
            .unwrap(),
        [0.; 4]
    );
    // No unpremultiplication occurs for transparent input, even with adversarial hidden RGB.
    assert_eq!(
        palette
            .quantize([f32::NAN, f32::INFINITY, -7., 0.], None)
            .unwrap(),
        [0.; 4]
    );
    assert!(palette.quantize([f32::NAN, 0., 0., 1.], None).is_err());
}

#[test]
fn indexed_palette_retains_declared_duplicates_and_partial_alpha_but_zeros_hidden_rgb() {
    let palette = PreparedPalette::new(
        &[[255, 19, 3, 0], [0, 0, 0, 0], RED, RED, [0, 0, 255, 128]],
        None,
        rate(60, 1),
        FrameSample::integer(0),
        FrameSample::integer(0),
    )
    .unwrap();
    assert_eq!(palette.entries.len(), 5);
    assert_eq!(
        codes(&palette),
        [[0; 4], [0; 4], RED, RED, [0, 0, 255, 128]]
    );
    assert_eq!(palette.entries[0].linear, [0.; 4]);
    assert_eq!(palette.entries[1].linear, [0.; 4]);
    let alpha = 128. / 255.;
    assert_eq!(palette.entries[4].linear, [0., 0., alpha, alpha]);
    for entry in &palette.entries {
        assert!(
            entry.linear[..3]
                .iter()
                .all(|channel| *channel >= 0. && *channel <= entry.linear[3])
        );
    }
}

#[test]
fn palette_gpu_record_contains_literal_linear_bits_integer_candidates_and_rgba_codes() {
    let palette = PreparedPalette::new(
        &[RED, GREEN, BLUE],
        None,
        rate(60, 1),
        FrameSample::integer(0),
        FrameSample::integer(0),
    )
    .unwrap();
    let bytes = palette.gpu_bytes();
    assert_eq!(bytes.len(), 96);
    // The 32-byte ABI has float RGBA, unsigned RGB15, then the exact sRGB byte code.
    let first: [u32; 8] = std::array::from_fn(|lane| {
        u32::from_le_bytes(bytes[lane * 4..lane * 4 + 4].try_into().unwrap())
    });
    assert_eq!(
        first,
        [0x3f80_0000, 0, 0, 0x3f80_0000, 32_767, 0, 0, 0xff00_00ff]
    );
    assert_eq!(&bytes[60..64], GREEN);
    assert_eq!(&bytes[92..96], BLUE);
}

#[test]
fn malformed_palette_bindings_return_errors_instead_of_dividing_or_indexing() {
    let make = |colors: &[[u8; 4]], cycle: Option<&PaletteCycle>| {
        PreparedPalette::new(
            colors,
            cycle,
            rate(60, 1),
            FrameSample::integer(0),
            FrameSample::integer(0),
        )
    };
    assert!(make(&[], None).is_err());
    assert!(make(&[BLACK; 257], None).is_err());
    for config in [
        PaletteCycle {
            length: 0,
            ..cycle()
        },
        PaletteCycle {
            start: 3,
            ..cycle()
        },
        PaletteCycle {
            phase_offset: 3,
            ..cycle()
        },
        PaletteCycle {
            rate_hz: FrameRate {
                numerator: 0,
                denominator: 1,
            },
            ..cycle()
        },
    ] {
        assert!(make(&[BLACK, RED, GREEN, BLUE, WHITE], Some(&config)).is_err());
    }
}

#[test]
fn signed_pixel_grid_matches_hard_coded_seven_by_five_coordinate_tables() {
    let expected_x = [0, 0, 3, 3, 3, 6, 6];
    let expected_y = [0, 2, 2, 4, 4];
    for (y, row) in expected_y.into_iter().enumerate() {
        for (x, column) in expected_x.into_iter().enumerate() {
            assert_eq!(
                grid_source([x as u32, y as u32], [3, 2], [-1, -3]),
                [column, row]
            );
        }
    }
    let partial_x = [-1, 2, 2, 2, 5, 5, 5];
    let partial_y = [1, 1, 3, 3, 5];
    // Partial edge cells keep their complete-cell center, which can lie outside the target.
    for (y, row) in partial_y.into_iter().enumerate() {
        for (x, column) in partial_x.into_iter().enumerate() {
            assert_eq!(
                grid_source([x as u32, y as u32], [3, 2], [-2, -2]),
                [column, row]
            );
        }
    }
}

#[test]
fn identity_grid_ignores_every_origin_without_large_signed_coordinate_overflow() {
    for origin in [[0, 0], [-1, 1], [i32::MIN, i32::MAX]] {
        for point in [[0, 0], [6, 4], [u32::MAX, u32::MAX]] {
            assert_eq!(grid_source(point, [1, 1], origin), point.map(i64::from));
        }
    }
}

fn affine(a: f64, b: f64, c: f64, d: f64, x: f64, y: f64) -> Affine {
    Affine { a, b, c, d, x, y }
}

#[test]
fn integer_nearest_enlargement_and_integral_display_ratios_use_half_open_texels() {
    let map = StrictRasterMap::new(
        affine(3., 0., 0., 3., 2., 1.),
        [2, 2],
        [2., 2.],
        [1, 1],
        [1, 1],
        [12, 12],
    )
    .unwrap();
    for (point, expected) in [
        ([2, 1], Some([0, 0])),
        ([4, 3], Some([0, 0])),
        ([5, 1], Some([1, 0])),
        ([7, 6], Some([1, 1])),
        ([1, 1], None),
        ([8, 1], None),
        ([2, 0], None),
        ([2, 7], None),
    ] {
        assert_eq!(map.texel(point, [2, 2]), expected, "{point:?}");
    }
    let display = StrictRasterMap::new(
        affine(1., 0., 0., 1., 0., 0.),
        [2, 2],
        [6., 4.],
        [1, 1],
        [1, 1],
        [6, 4],
    )
    .unwrap();
    assert_eq!(display.texel([2, 1], [2, 2]), Some([0, 0]));
    assert_eq!(display.texel([3, 2], [2, 2]), Some([1, 1]));
    assert_eq!(display.texel([5, 3], [2, 2]), Some([1, 1]));
}

#[test]
fn quarter_turn_swaps_non_square_cell_axes_without_float_inverse_rounding() {
    let map = StrictRasterMap::new(
        affine(0., 3., -2., 0., 6., 3.),
        [3, 2],
        [3., 2.],
        [1, 1],
        [2, 3],
        [12, 15],
    )
    .unwrap();
    for (point, expected) in [
        ([5, 3], Some([0, 0])),
        ([4, 5], Some([0, 0])),
        ([3, 3], Some([0, 1])),
        ([2, 11], Some([2, 1])),
        ([6, 3], None),
        ([1, 3], None),
        ([5, 12], None),
        ([5, 2], None),
    ] {
        assert_eq!(map.texel(point, [3, 2]), expected, "{point:?}");
    }
}

#[test]
fn reflection_and_grouped_native_cells_keep_exact_inverse_ownership() {
    let reflected = StrictRasterMap::new(
        affine(-3., 0., 0., 2., 9., 2.),
        [2, 2],
        [2., 2.],
        [1, 1],
        [3, 2],
        [12, 8],
    )
    .unwrap();
    for (point, expected) in [
        ([8, 2], Some([0, 0])),
        ([6, 3], Some([0, 0])),
        ([5, 2], Some([1, 0])),
        ([3, 5], Some([1, 1])),
        ([9, 2], None),
        ([2, 2], None),
    ] {
        assert_eq!(reflected.texel(point, [2, 2]), expected, "{point:?}");
    }
    let grouped = StrictRasterMap::new(
        affine(3., 0., 0., 2., 0., 0.),
        [4, 6],
        [4., 6.],
        [2, 3],
        [6, 6],
        [12, 12],
    )
    .unwrap();
    assert_eq!(grouped.texel([5, 5], [4, 6]), Some([1, 2]));
    assert_eq!(grouped.texel([6, 6], [4, 6]), Some([2, 3]));
    assert_eq!(grouped.texel([11, 11], [4, 6]), Some([3, 5]));
}

#[test]
fn strict_map_rejects_fractional_cancellation_shear_cell_mismatch_and_shader_overflow() {
    let next = f64::from_bits(0x3ff0_0000_0000_0001);
    let previous = f64::from_bits(0x3fef_ffff_ffff_ffff);
    // Rounded product 1 conceals exact 1+2^-53-2^-105, which cannot prove an integer lattice.
    assert_eq!(next * previous, 1.);
    assert!(
        StrictRasterMap::new(
            affine(next, 0., 0., 1., 0., 0.),
            [1, 1],
            [previous, 1.],
            [1, 1],
            [1, 1],
            [8, 8]
        )
        .is_err()
    );
    for transform in [
        affine(1.5, 0., 0., 1., 0., 0.),
        affine(1., 0., 0., 1., 0.5, 0.),
        affine(1., 0., 1., 1., 0., 0.),
        affine(f64::EPSILON, 1., -1., f64::EPSILON, 0., 0.),
        affine(1., 0., 1., 0., 0., 0.),
        affine(0., 0., 0., 1., 0., 0.),
    ] {
        assert!(StrictRasterMap::new(transform, [2, 2], [2., 2.], [1, 1], [1, 1], [8, 8]).is_err());
    }
    let identity = affine(1., 0., 0., 1., 0., 0.);
    assert!(StrictRasterMap::new(identity, [3, 2], [4., 2.], [1, 1], [1, 1], [8, 8]).is_err());
    assert!(StrictRasterMap::new(identity, [3, 2], [3., 2.], [2, 1], [1, 1], [8, 8]).is_err());
    assert!(StrictRasterMap::new(identity, [2, 2], [2., 2.], [1, 1], [2, 1], [8, 8]).is_err());
    assert!(
        StrictRasterMap::new(
            affine(1., 0., 0., 1., 1_048_576., 0.),
            [4096, 1],
            [4096., 1.],
            [4096, 1],
            [1, 1],
            [16_384, 1]
        )
        .is_err()
    );
}
