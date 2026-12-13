//! Mip chain tests use explicit numeric references, not a GPU or a video.
use super::*;

fn pixel(v: f32) -> [f32; 4] {
    [v, v, v, 1.0]
}
fn near(a: f32, b: f32) {
    assert!((a - b).abs() < 0.000001, "{a} != {b}");
}

// Independent copy of the prior area-overlap method checks bit identity, including
// levels that transition from odd dimensions into power-of-two dimensions.
fn legacy_levels(base: &[[f32; 4]], mut sw: u32, mut sh: u32) -> Vec<Vec<[f32; 4]>> {
    let mut levels: Vec<Vec<[f32; 4]>> = Vec::new();
    while sw > 1 || sh > 1 {
        let (dw, dh) = ((sw / 2).max(1), (sh / 2).max(1));
        let mut next = Vec::with_capacity((dw * dh) as usize);
        let source = levels.last().map_or(base, Vec::as_slice);
        for y in 0..dh {
            for x in 0..dw {
                let (x0, x1) = (
                    u64::from(x) * u64::from(sw),
                    u64::from(x + 1) * u64::from(sw),
                );
                let (y0, y1) = (
                    u64::from(y) * u64::from(sh),
                    u64::from(y + 1) * u64::from(sh),
                );
                let mut sums = [0.0_f64; 3];
                for sy in y0 / u64::from(dh)..y1.div_ceil(u64::from(dh)) {
                    let wy = y1.min((sy + 1) * u64::from(dh)) - y0.max(sy * u64::from(dh));
                    for sx in x0 / u64::from(dw)..x1.div_ceil(u64::from(dw)) {
                        let wx = x1.min((sx + 1) * u64::from(dw)) - x0.max(sx * u64::from(dw));
                        for c in 0..3 {
                            sums[c] += f64::from(source[(sy * u64::from(sw) + sx) as usize][c])
                                * (wx * wy) as f64;
                        }
                    }
                }
                let area = f64::from(sw) * f64::from(sh);
                next.push([
                    (sums[0] / area) as f32,
                    (sums[1] / area) as f32,
                    (sums[2] / area) as f32,
                    1.,
                ]);
            }
        }
        levels.push(next);
        (sw, sh) = (dw, dh);
    }
    levels
}

#[test]
fn power_of_two_fast_path_matches_prior_area_filter_bits() {
    for (w, h) in [(1, 32), (32, 1), (64, 32), (4, 6), (31, 17)] {
        let mut seed = 0x9e37_79b9_u32;
        let base: Vec<_> = (0..w * h)
            .map(|i| {
                let mut p = [0.0_f32; 4];
                for channel in p.iter_mut().take(3) {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    *channel = if i % 19 == 0 {
                        f32::from_bits(1)
                    } else {
                        (seed >> 8) as f32 / 16_777_215.0
                    };
                }
                p[3] = 1.0;
                p
            })
            .collect();
        let old = legacy_levels(&base, w, h);
        let current = MipChain3d::build(w, h, &base, u64::MAX, u64::MAX).unwrap();
        assert_eq!(old.len(), current.levels.len());
        for (level, (expected, actual)) in old.iter().zip(&current.levels).enumerate() {
            assert_eq!(expected.len(), actual.pixels.len());
            for (i, (a, b)) in expected.iter().zip(&actual.pixels).enumerate() {
                assert_eq!(
                    a.map(f32::to_bits),
                    b.map(f32::to_bits),
                    "{w}x{h} level {level} pixel {i}"
                );
            }
        }
    }
}

#[test]
fn power_of_two_work_receipt_keeps_exact_admission_boundary() {
    // 1024² produces ten derived levels containing 349,525 texels in total.
    let expected_work = 1024 * 1024 * 4 + 349_525 * POWER_OF_TWO_PIXEL_WORK + 10 * 128;
    let admitted = MipChain3d::preflight(1024, 1024, 1024 * 1024, u64::MAX, expected_work).unwrap();
    assert_eq!(admitted.work, expected_work);
    assert!(matches!(
        MipChain3d::preflight(1024, 1024, 1024 * 1024, u64::MAX, expected_work - 1),
        Err(MipError3d::Work)
    ));
}

#[test]
fn fast_mip_path_matches_area_oracle_across_random_finite_texels() {
    let mut seed = 0x4e67_c6a7_u32;
    // Mix positive normal/subnormal f32 bit patterns with exact endpoint values.
    for case in 0..128 {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let w = 1 << (seed % 7);
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let h = 1 << (seed % 7);
        let mut base = Vec::with_capacity((w * h) as usize);
        for i in 0..w * h {
            let mut rgba = [0.0_f32; 4];
            for channel in rgba.iter_mut().take(3) {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let bits = match (case + i) % 17 {
                    0 => 0,
                    1 => 0x8000_0000, // Preserve negative zero through both filters.
                    2 => 0x3f80_0000,
                    _ => seed % 0x3f80_0000,
                };
                *channel = f32::from_bits(bits);
            }
            rgba[3] = 1.0;
            base.push(rgba);
        }
        let expected = legacy_levels(&base, w, h);
        let actual = MipChain3d::build(w, h, &base, u64::MAX, u64::MAX).unwrap();
        assert_eq!(actual.levels.len(), expected.len());
        for (level, (old, new)) in expected.iter().zip(&actual.levels).enumerate() {
            for (pixel, (a, b)) in old.iter().zip(&new.pixels).enumerate() {
                assert_eq!(
                    a.map(f32::to_bits),
                    b.map(f32::to_bits),
                    "case={case} size={w}x{h} level={level} pixel={pixel}"
                );
            }
        }
    }
}

#[test]
#[ignore = "controlled local mip construction benchmark"]
fn compare_power_of_two_build_speed_and_bits() {
    use std::{hint::black_box, time::Instant};
    let mut seed = 0x1234_5678_u32;
    let base: Vec<_> = (0..1024 * 1024)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let a = (seed >> 8) as f32 / 16_777_215.0;
            [a, 1.0 - a, a * 0.5, 1.0]
        })
        .collect();
    let mut old_times = Vec::new();
    let mut new_times = Vec::new();
    for round in 0..6 {
        // Alternate order to reduce systematic cache/thermal bias.
        let mut old = None;
        let mut new = None;
        for fast in if round % 2 == 0 {
            [false, true]
        } else {
            [true, false]
        } {
            let start = Instant::now();
            if fast {
                new = Some(
                    MipChain3d::build(1024, 1024, black_box(&base), u64::MAX, u64::MAX).unwrap(),
                );
                new_times.push(start.elapsed());
            } else {
                // Match the production builder's base-texel validation cost.
                assert!(!black_box(&base).iter().any(|p| {
                    p[3] != 1.0
                        || p[..3]
                            .iter()
                            .any(|c| !c.is_finite() || !(0.0..=1.0).contains(c))
                }));
                old = Some(legacy_levels(black_box(&base), 1024, 1024));
                old_times.push(start.elapsed());
            }
        }
        for (a, b) in old.unwrap().iter().zip(&new.unwrap().levels) {
            assert_eq!(a.len(), b.pixels.len());
            assert!(
                a.iter()
                    .zip(&b.pixels)
                    .all(|(x, y)| x.map(f32::to_bits) == y.map(f32::to_bits))
            );
        }
    }
    eprintln!(
        "1024 mip build legacy={old_times:?} fast={new_times:?}; both validate base texels, fast also performs admission"
    );
}

#[test]
fn odd_footprints_retain_edge_area_and_reach_global_average() {
    // Five source pixels divide into two equal 2.5-pixel footprints.
    let base = [pixel(0.0), pixel(0.0), pixel(0.0), pixel(0.0), pixel(1.0)];
    let chain = MipChain3d::build(5, 1, &base, u64::MAX, u64::MAX).unwrap();
    assert_eq!(chain.level_count(), 3);
    assert_eq!((chain.levels[0].width, chain.levels[0].height), (2, 1));
    near(chain.levels[0].pixels[0][0], 0.0);
    near(chain.levels[0].pixels[1][0], 0.4);
    near(chain.levels[1].pixels[0][0], 0.2);
    near(chain.sample([1.0, 0.5], 1.0).unwrap()[0], 0.4);
    near(chain.sample([1.0, 0.5], 2.0).unwrap()[0], 0.2);
    near(chain.sample([1.0, 0.5], 1.5).unwrap()[0], 0.3);
    // The vertical 1×N case obeys the same footprint, including its last row.
    let vertical = MipChain3d::build(1, 5, &base, u64::MAX, u64::MAX).unwrap();
    assert_eq!(
        (vertical.levels[0].width, vertical.levels[0].height),
        (1, 2)
    );
    near(vertical.sample([0.5, 1.0], 1.0).unwrap()[0], 0.4);
    near(vertical.sample([0.5, 1.0], 2.0).unwrap()[0], 0.2);
}

#[test]
fn odd_two_dimensional_area_includes_last_corner() {
    let mut base = [pixel(0.0); 9];
    base[8] = pixel(1.0);
    let chain = MipChain3d::build(3, 3, &base, u64::MAX, u64::MAX).unwrap();
    assert_eq!(chain.level_count(), 2);
    near(chain.sample([0.5, 0.5], 1.0).unwrap()[0], 1.0 / 9.0);
}

#[test]
fn minified_one_texel_checker_stays_at_linear_average() {
    // Each 2×2 source cell has equal black and white area at every mip above zero.
    let base: Vec<_> = (0..64)
        .flat_map(|y| (0..64).map(move |x| pixel(((x ^ y) & 1) as f32)))
        .collect();
    let chain = MipChain3d::build(64, 64, &base, u64::MAX, u64::MAX).unwrap();
    for uv in [[0.123, 0.456], [0.127, 0.456], [0.99, 0.01]] {
        near(chain.sample(uv, 2.75).unwrap()[0], 0.5);
    }
}

#[test]
fn base_bilinear_edges_lod_clamping_and_invalid_input() {
    let base = [pixel(0.0), pixel(1.0), pixel(1.0), pixel(0.0)];
    let chain = MipChain3d::build(2, 2, &base, u64::MAX, u64::MAX).unwrap();
    near(chain.sample([-10.0, -10.0], -1.0).unwrap()[0], 0.0);
    near(chain.sample([1.0, 0.0], 0.0).unwrap()[0], 1.0);
    near(chain.sample([0.5, 0.5], 0.0).unwrap()[0], 0.5);
    near(chain.sample([0.0, 0.0], 500.0).unwrap()[0], 0.5);
    near(chain.sample([0.0, 0.0], 0.5).unwrap()[0], 0.25);
    assert_eq!(
        chain.sample([f32::NAN, 0.0], 0.0),
        Err(MipError3d::InvalidSample)
    );
    assert_eq!(
        chain.sample([0.0, 0.0], f32::INFINITY),
        Err(MipError3d::InvalidSample)
    );
    let mut bad = base;
    bad[0][3] = 0.5;
    assert!(matches!(
        MipChain3d::build(2, 2, &bad, u64::MAX, u64::MAX),
        Err(MipError3d::InvalidTexels)
    ));
    bad = base;
    bad[0][1] = f32::NAN;
    assert!(matches!(
        MipChain3d::build(2, 2, &bad, u64::MAX, u64::MAX),
        Err(MipError3d::InvalidTexels)
    ));
}

#[test]
fn actual_capacity_and_work_receipts_are_enforced() {
    let base = [pixel(0.5); 15];
    let admitted = MipChain3d::build(3, 5, &base, u64::MAX, u64::MAX).unwrap();
    let (b, w) = (admitted.owned_bytes(), admitted.model_work());
    assert!(MipChain3d::build(3, 5, &base, b, w).is_ok());
    assert!(matches!(
        MipChain3d::build(3, 5, &base, b - 1, w),
        Err(MipError3d::Bytes)
    ));
    assert!(matches!(
        MipChain3d::build(3, 5, &base, b, w - 1),
        Err(MipError3d::Work)
    ));
    // Single texel needs no derived payload, but still has a bounded owner and validation work.
    let one = [pixel(0.2)];
    let chain = MipChain3d::build(1, 1, &one, u64::MAX, u64::MAX).unwrap();
    assert_eq!(chain.level_count(), 1);
    near(chain.sample([10.0, -10.0], 100.0).unwrap()[0], 0.2);
}

#[test]
fn preflight_predicts_nominal_cost_without_inspecting_texels() {
    for (w, h) in [(3, 5), (1, 7), (1, 1)] {
        let base = vec![pixel(0.5); (w * h) as usize];
        let plan = MipChain3d::preflight(w, h, base.len(), u64::MAX, u64::MAX).unwrap();
        let chain = MipChain3d::build(w, h, &base, u64::MAX, u64::MAX).unwrap();
        assert!(chain.owned_bytes() >= plan.nominal_bytes);
        assert_eq!(chain.model_work(), plan.work);
        assert_eq!(
            MipChain3d::preflight(w, h, base.len(), plan.nominal_bytes - 1, plan.work),
            Err(MipError3d::Bytes)
        );
        assert_eq!(
            MipChain3d::preflight(w, h, base.len(), plan.nominal_bytes, plan.work - 1),
            Err(MipError3d::Work)
        );
        let mut invalid = base;
        invalid[0][3] = 0.0;
        // Shape admission alone must never be mistaken for texel validation.
        assert!(MipChain3d::preflight(w, h, invalid.len(), u64::MAX, u64::MAX).is_ok());
        assert!(matches!(
            MipChain3d::build(w, h, &invalid, u64::MAX, u64::MAX),
            Err(MipError3d::InvalidTexels)
        ));
    }
}
