//! Pure, deterministic math shared by the CPU effects and GPU conformance tests.

use crate::RenderError;
use rve_scene::{EvaluatedLiquidBlob, EvaluatedLiquidField, Gradient, SampleEdge};

pub(super) struct PreparedLiquid {
    pub field: EvaluatedLiquidField,
    pub inverse: [f32; 6],
    /// Exact binary local-coordinate scale; gradients can preserve their own coordinate contract.
    #[cfg(any(feature = "gpu", test))]
    pub scale: f64,
}

pub(super) fn prepare_liquid(
    field: &EvaluatedLiquidField,
    inverse: [f32; 6],
    width: u32,
    height: u32,
    paint: Option<&Gradient>,
) -> Result<PreparedLiquid, RenderError> {
    let mut minimum = f64::INFINITY;
    let mut maximum = 0.0_f64;
    let mut admit = |value: f64| -> Result<(), RenderError> {
        if !value.is_finite() {
            return Err(RenderError::LiquidDynamicRange);
        }
        let magnitude = value.abs();
        if magnitude > 0.0 {
            minimum = minimum.min(magnitude);
            maximum = maximum.max(magnitude);
        }
        Ok(())
    };
    for value in inverse {
        admit(f64::from(value))?;
    }
    for blob in &field.blobs {
        admit(f64::from(blob.center[0]))?;
        admit(f64::from(blob.center[1]))?;
        admit(f64::from(blob.radius))?;
    }
    admit(f64::from(field.smoothness))?;
    admit(f64::from(field.soft_edge))?;
    if let Some(paint) = paint {
        match paint {
            Gradient::Linear { start, end, .. } | Gradient::LinearSrgb { start, end, .. } => {
                for value in start.iter().chain(end) {
                    admit(*value)?;
                }
                // A normalized nonzero length also keeps the shader's reciprocal in its normal range.
                admit((end[0] - start[0]).hypot(end[1] - start[1]))?;
            }
            Gradient::Radial { center, radius, .. } => {
                for value in center {
                    admit(*value)?;
                }
                admit(*radius)?;
            }
        }
    }
    // Include mapped viewport extrema, not just matrix coefficients, when bounding arithmetic.
    for axis in 0..2 {
        admit(
            f64::from(inverse[axis]).abs() * f64::from(width)
                + f64::from(inverse[axis + 2]).abs() * f64::from(height)
                + f64::from(inverse[axis + 4]).abs(),
        )?;
    }
    if width == 0 || height == 0 || !minimum.is_finite() || maximum == 0.0 {
        return Err(RenderError::LiquidDynamicRange);
    }
    // Authored gradient geometry can itself be f64 subnormal; derive its exact exponent too.
    let floor_exponent = |value: f64| {
        let bits = value.to_bits();
        let exponent = ((bits >> 52) & 0x7ff) as i32;
        if exponent == 0 {
            -1074 + 63 - bits.leading_zeros() as i32
        } else {
            exponent - 1023
        }
    };
    let is_power_of_two = |value: f64| {
        let bits = value.to_bits();
        if bits >> 52 == 0 {
            bits.is_power_of_two()
        } else {
            bits & ((1_u64 << 52) - 1) == 0
        }
    };
    let min_exponent = floor_exponent(minimum);
    let max_exponent = floor_exponent(maximum) + i32::from(!is_power_of_two(maximum));
    // Keep 26 exponent bits above the subnormal boundary for quarter-pixel mapping and cancellation.
    let lower_shift = -100 - min_exponent;
    let upper_shift = 60 - max_exponent;
    if lower_shift > upper_shift {
        return Err(RenderError::LiquidDynamicRange);
    }
    let shift = if lower_shift <= 0 && upper_shift >= 0 {
        // Preserve all ordinary material bits; normalization is only required outside the safe band.
        0
    } else {
        (-max_exponent).clamp(lower_shift, upper_shift)
    };
    let scale = 2.0_f64.powi(shift);
    let scaled = |value: f32| -> Result<f32, RenderError> {
        let result = (f64::from(value) * scale) as f32;
        if result == 0.0 && value == 0.0 || result.is_normal() {
            Ok(result)
        } else {
            Err(RenderError::LiquidDynamicRange)
        }
    };
    let mut normalized_inverse = [0.0; 6];
    for (target, source) in normalized_inverse.iter_mut().zip(inverse) {
        *target = scaled(source)?;
    }
    let mut blobs = Vec::with_capacity(field.blobs.len());
    for blob in &field.blobs {
        blobs.push(EvaluatedLiquidBlob {
            center: [scaled(blob.center[0])?, scaled(blob.center[1])?],
            radius: scaled(blob.radius)?,
        });
    }
    Ok(PreparedLiquid {
        field: EvaluatedLiquidField {
            blobs,
            smoothness: scaled(field.smoothness)?,
            soft_edge: scaled(field.soft_edge)?,
        },
        inverse: normalized_inverse,
        #[cfg(any(feature = "gpu", test))]
        scale,
    })
}

pub(super) fn bloom_scalar(value: f64) -> f32 {
    // WGSL permits subnormal flushing; choose the same hard-zero threshold on every backend.
    let rounded = value as f32;
    if rounded.is_normal() { rounded } else { 0.0 }
}

pub(super) const BAYER8: [u8; 64] = [
    0, 32, 8, 40, 2, 34, 10, 42, 48, 16, 56, 24, 50, 18, 58, 26, 12, 44, 4, 36, 14, 46, 6, 38, 60,
    28, 52, 20, 62, 30, 54, 22, 3, 35, 11, 43, 1, 33, 9, 41, 51, 19, 59, 27, 49, 17, 57, 25, 15,
    47, 7, 39, 13, 45, 5, 37, 63, 31, 55, 23, 61, 29, 53, 21,
];

pub(super) fn avalanche(mut value: u32) -> u32 {
    value ^= value >> 16;
    value = value.wrapping_mul(0x7feb_352d);
    value ^= value >> 15;
    value = value.wrapping_mul(0x846c_a68b);
    value ^ (value >> 16)
}

pub(super) fn field_hash(seed: u64, tick: u64, x: u32, y: u32, channel: u32) -> u32 {
    // Sequential folding distinguishes the roles of high/low seed, time and coordinates.
    let mut hash = 0x6d2b_79f5;
    for value in [
        seed as u32,
        (seed >> 32) as u32,
        tick as u32,
        (tick >> 32) as u32,
        x,
        y,
        channel,
    ] {
        hash = avalanche(hash ^ value);
    }
    hash
}

pub(super) fn noise(seed: u64, tick: u64, x: u32, y: u32, channel: u32) -> f32 {
    (field_hash(seed, tick, x, y, channel) >> 8) as f32 * (1.0 / 16_777_215.0) - 0.5
}

// Reference implementation for the cached variant's bit-identity test and feature-gated callers.
#[allow(dead_code)]
pub(super) fn displacement(seed: u64, tick: u64, point: [f32; 2], cell: f32) -> [f32; 2] {
    let q = point.map(|value| value / cell);
    let base = q.map(f32::floor);
    let fraction = [q[0] - base[0], q[1] - base[1]];
    let t = fraction.map(|value| value * value * (3.0 - 2.0 * value));
    // Current output coordinates are nonnegative; wrapping additions define every cell edge.
    let x = base[0] as u32;
    let y = base[1] as u32;
    std::array::from_fn(|channel| {
        let a = noise(seed, tick, x, y, channel as u32) * 2.0;
        let b = noise(seed, tick, x.wrapping_add(1), y, channel as u32) * 2.0;
        let c = noise(seed, tick, x, y.wrapping_add(1), channel as u32) * 2.0;
        let d = noise(
            seed,
            tick,
            x.wrapping_add(1),
            y.wrapping_add(1),
            channel as u32,
        ) * 2.0;
        let top = a + (b - a) * t[0];
        let bottom = c + (d - c) * t[0];
        top + (bottom - top) * t[1]
    })
}

/// `displacement` with the eight corner hashes kept while consecutive points stay in one cell.
/// The hashes are a pure function of the cell, so the result is bit-identical.
pub(super) struct DisplacementField {
    seed: u64,
    tick: u64,
    cell: f32,
    key: Option<[u32; 2]>,
    corners: [[f32; 4]; 2],
}

impl DisplacementField {
    pub(super) fn new(seed: u64, tick: u64, cell: f32) -> Self {
        Self {
            seed,
            tick,
            cell,
            key: None,
            corners: [[0.0; 4]; 2],
        }
    }

    pub(super) fn at(&mut self, point: [f32; 2]) -> [f32; 2] {
        let q = point.map(|value| value / self.cell);
        let base = q.map(f32::floor);
        let fraction = [q[0] - base[0], q[1] - base[1]];
        let t = fraction.map(|value| value * value * (3.0 - 2.0 * value));
        let x = base[0] as u32;
        let y = base[1] as u32;
        if self.key != Some([x, y]) {
            let (seed, tick) = (self.seed, self.tick);
            self.corners = std::array::from_fn(|channel| {
                let channel = channel as u32;
                [
                    noise(seed, tick, x, y, channel) * 2.0,
                    noise(seed, tick, x.wrapping_add(1), y, channel) * 2.0,
                    noise(seed, tick, x, y.wrapping_add(1), channel) * 2.0,
                    noise(seed, tick, x.wrapping_add(1), y.wrapping_add(1), channel) * 2.0,
                ]
            });
            self.key = Some([x, y]);
        }
        std::array::from_fn(|channel| {
            let [a, b, c, d] = self.corners[channel];
            let top = a + (b - a) * t[0];
            let bottom = c + (d - c) * t[0];
            top + (bottom - top) * t[1]
        })
    }
}

pub(super) fn bilinear(
    pixels: &[[f32; 4]],
    width: u32,
    height: u32,
    point: [f32; 2],
    edge: SampleEdge,
) -> [f32; 4] {
    let mut p = [point[0] - 0.5, point[1] - 0.5];
    if edge == SampleEdge::Clamp {
        p[0] = p[0].clamp(0.0, (width - 1) as f32);
        p[1] = p[1].clamp(0.0, (height - 1) as f32);
    }
    let base = p.map(f32::floor);
    let fraction = [p[0] - base[0], p[1] - base[1]];
    let mut result = [0.0; 4];
    let x0 = base[0] as i64;
    let y0 = base[1] as i64;
    // The interior test covers all four neighbors and keeps the established accumulation order.
    if base[0].is_finite()
        && base[1].is_finite()
        && x0 >= 0
        && y0 >= 0
        && x0 < i64::from(width) - 1
        && y0 < i64::from(height) - 1
    {
        for (dx, wx) in [(0_i64, 1.0 - fraction[0]), (1, fraction[0])] {
            for (dy, wy) in [(0_i64, 1.0 - fraction[1]), (1, fraction[1])] {
                let x = (x0 + dx) as usize;
                let y = (y0 + dy) as usize;
                let sample = pixels[y * width as usize + x];
                for channel in 0..4 {
                    result[channel] += sample[channel] * wx * wy;
                }
            }
        }
        return result;
    }
    for (dx, wx) in [(0_i64, 1.0 - fraction[0]), (1, fraction[0])] {
        for (dy, wy) in [(0_i64, 1.0 - fraction[1]), (1, fraction[1])] {
            let x = base[0] as i64 + dx;
            let y = base[1] as i64 + dy;
            if x >= 0 && y >= 0 && x < i64::from(width) && y < i64::from(height) {
                let sample = pixels[y as usize * width as usize + x as usize];
                for channel in 0..4 {
                    result[channel] += sample[channel] * wx * wy;
                }
            }
        }
    }
    result
}

pub(super) fn liquid_distance(field: &EvaluatedLiquidField, point: [f32; 2]) -> f32 {
    if point.iter().any(|value| !value.is_finite()) {
        return f32::INFINITY;
    }
    let mut distance = f32::INFINITY;
    for blob in &field.blobs {
        let dx = point[0] - blob.center[0];
        let dy = point[1] - blob.center[1];
        // Scale before squaring: a legal tiny placement can produce enormous local coordinates.
        let maximum = dx.abs().max(dy.abs());
        let length = if maximum == 0.0 {
            0.0
        } else {
            let nx = dx / maximum;
            let ny = dy / maximum;
            maximum * (nx * nx + ny * ny).sqrt()
        };
        let current = length - blob.radius;
        if !distance.is_finite() || !current.is_finite() {
            distance = distance.min(current);
            continue;
        }
        // Polynomial smooth union is evaluated in authored order, without a per-blob surface.
        let h = if field.smoothness > 0.0 {
            ((field.smoothness - (distance - current).abs()).max(0.0)) / field.smoothness
        } else {
            0.0
        };
        distance = distance.min(current) - h * h * field.smoothness * 0.25;
    }
    distance
}

pub(super) fn liquid_coverage(
    field: &EvaluatedLiquidField,
    inverse: [f32; 6],
    x: u32,
    y: u32,
) -> f32 {
    let mut coverage = 0.0;
    for dy in [0.25, 0.75] {
        for dx in [0.25, 0.75] {
            let p = [x as f32 + dx, y as f32 + dy];
            let local = [
                inverse[0] * p[0] + inverse[2] * p[1] + inverse[4],
                inverse[1] * p[0] + inverse[3] * p[1] + inverse[5],
            ];
            let distance = liquid_distance(field, local);
            coverage += if field.soft_edge > 0.0 {
                (0.5 - distance / field.soft_edge).clamp(0.0, 1.0)
            } else if distance <= 0.0 {
                1.0
            } else {
                0.0
            };
        }
    }
    coverage * 0.25
}

pub(super) fn dither_code(encoded: f32, x: u32, y: u32) -> u8 {
    let threshold = (f32::from(BAYER8[((y & 7) * 8 + (x & 7)) as usize]) + 0.5) / 64.0;
    (encoded.clamp(0.0, 1.0) * 255.0 + threshold)
        .floor()
        .clamp(0.0, 255.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_displacement_field_is_bit_identical_to_displacement() {
        for (seed, tick, cell) in [
            (1_u64, 0_u64, 24.0_f32),
            (u64::MAX, 9, 1.0),
            (77, 1 << 40, 0.37),
            (5, 5, 1000.0),
        ] {
            let mut field = DisplacementField::new(seed, tick, cell);
            // Row order, then a scattered order that revisits and leaves cells.
            let mut points: Vec<[f32; 2]> = (0..40)
                .flat_map(|y| (0..70).map(move |x| [x as f32 + 0.5, y as f32 + 0.5]))
                .collect();
            points.extend((0..500_u32).map(|index| {
                [
                    (avalanche(index) % 4000) as f32 * 0.25,
                    (avalanche(!index) % 4000) as f32 * 0.25,
                ]
            }));
            points.extend([
                [0.0, 0.0],
                [-3.5, 2.0],
                [f32::NAN, 1.0],
                [f32::INFINITY, 1.0],
                [5e9, 5e9],
            ]);
            for point in points {
                assert_eq!(
                    field.at(point).map(f32::to_bits),
                    displacement(seed, tick, point, cell).map(f32::to_bits),
                    "{seed} {tick} {cell} {point:?}"
                );
            }
        }
    }
    fn circle(radius: f32) -> EvaluatedLiquidField {
        EvaluatedLiquidField {
            blobs: vec![EvaluatedLiquidBlob {
                center: [0.0, 0.0],
                radius,
            }],
            smoothness: 0.0,
            soft_edge: 0.0,
        }
    }
    #[test]
    fn liquid_binary_preparation_preserves_ordinary_bits_and_visible_tiny_geometry() {
        let field = circle(7.0);
        let inverse = [1.0, 0.0, 0.0, 1.0, -4.0, 3.0];
        let unchanged = prepare_liquid(&field, inverse, 32, 24, None).unwrap();
        assert_eq!(unchanged.scale, 1.0);
        assert_eq!(unchanged.field, field);
        assert_eq!(
            unchanged.inverse.map(f32::to_bits),
            inverse.map(f32::to_bits)
        );
        let field = circle(1e-37);
        let raw_inverse = [1e-38, 0.0, 0.0, 1e-38, 0.0, 0.0];
        let normalized = prepare_liquid(&field, raw_inverse, 32, 24, None).unwrap();
        assert!(normalized.scale > 1.0);
        assert!(normalized.field.blobs[0].radius.is_normal());
        for value in normalized.inverse {
            assert!(value == 0.0 || value.is_normal());
        }
        let mut area = 0.0;
        for y in 0..24 {
            for x in 0..32 {
                let actual = liquid_coverage(&normalized.field, normalized.inverse, x, y);
                assert_eq!(actual, liquid_coverage(&field, raw_inverse, x, y));
                area += actual;
            }
        }
        assert!(
            (area - std::f32::consts::PI * 25.0).abs() < 2.0,
            "quarter-circle area {area}"
        );
        assert_eq!(
            liquid_coverage(&normalized.field, normalized.inverse, 8, 0),
            1.0
        );
        assert_eq!(
            liquid_coverage(&normalized.field, normalized.inverse, 11, 0),
            0.0
        );
    }
    #[test]
    fn unrepresentable_liquid_dynamic_range_has_a_shared_typed_error() {
        let field = circle(f32::from_bits(1));
        assert!(matches!(
            prepare_liquid(&field, [1e38, 0.0, 0.0, 1e38, 0.0, 0.0], 32, 24, None),
            Err(RenderError::LiquidDynamicRange)
        ));
    }
    #[test]
    fn liquid_normalization_includes_far_gradient_and_rejects_impossible_gradient_span() {
        let field = circle(1e-37);
        let inverse = [1e-38, 0.0, 0.0, 1e-38, 0.0, 0.0];
        let gradient = Gradient::Linear {
            start: [0.0, 0.0],
            end: [1e9, 0.0],
            stops: vec![],
        };
        let prepared = prepare_liquid(&field, inverse, 32, 24, Some(&gradient)).unwrap();
        assert_eq!(prepared.scale, 134_217_728.0);
        assert!(((1e9 * prepared.scale) as f32).is_normal());
        assert!(((1.0 / (1e9 * prepared.scale)) as f32).is_normal());
        let impossible = Gradient::Radial {
            center: [0.0, 0.0],
            radius: 1e-300,
            stops: vec![],
        };
        assert!(matches!(
            prepare_liquid(&field, inverse, 32, 24, Some(&impossible)),
            Err(RenderError::LiquidDynamicRange)
        ));
    }
    #[test]
    fn bayer_ranks_are_complete_and_unbiased_at_half_code() {
        let mut ranks = BAYER8;
        ranks.sort();
        assert_eq!(ranks, std::array::from_fn(|index| index as u8));
        let sum: u32 = (0..8)
            .flat_map(|y| (0..8).map(move |x| u32::from(dither_code(12.5 / 255.0, x, y))))
            .sum();
        assert_eq!(sum, 12 * 64 + 32);
        for x in 0..8 {
            for y in 0..8 {
                assert_eq!(dither_code(0.0, x, y), 0);
                assert_eq!(dither_code(1.0, x, y), 255);
            }
        }
    }
    #[test]
    fn hash_preserves_high_clock_seed_bits_and_field_roles() {
        let original = field_hash(17, 29, 3, 7, 0);
        assert_eq!(field_hash(0, 0, 0, 0, 0), 65_151_844);
        assert_eq!(original, 513_088_229);
        assert_eq!(
            field_hash(17 | (1 << 48), 29 | (1 << 48), 3, 7, 2),
            2_886_258_536
        );
        assert_ne!(original, field_hash(17 | (1 << 48), 29, 3, 7, 0));
        assert_ne!(original, field_hash(17, 29 | (1 << 48), 3, 7, 0));
        assert_ne!(original, field_hash(29, 17, 3, 7, 0));
        assert_eq!(noise(17, 29, 3, 7, 0), noise(17, 29, 3, 7, 0));
    }
    #[test]
    fn smooth_liquid_union_has_declared_center_and_far_field_behavior() {
        let field = EvaluatedLiquidField {
            blobs: vec![
                rve_scene::EvaluatedLiquidBlob {
                    center: [0.0, 0.0],
                    radius: 2.0
                };
                2
            ],
            smoothness: 4.0,
            soft_edge: 1.0,
        };
        // Two coincident circles grow by k/4 under the documented polynomial smooth union.
        assert_eq!(liquid_distance(&field, [0.0, 0.0]), -3.0);
        assert_eq!(liquid_distance(&field, [3.0, 0.0]), 0.0);
        assert!(liquid_distance(&field, [1e30, 1e30]).is_finite());
        assert!(liquid_distance(&field, [f32::INFINITY, 0.0]).is_infinite());
        assert_eq!(
            liquid_coverage(&field, [1e30, 0.0, 0.0, 1e30, 0.0, 0.0], 1, 1),
            0.0
        );
    }
    #[test]
    fn interior_bilinear_matches_original_float_bits() {
        // Preserve the old full per-neighbor checks as the independent reference.
        fn original(
            pixels: &[[f32; 4]],
            width: u32,
            height: u32,
            point: [f32; 2],
            edge: SampleEdge,
        ) -> [f32; 4] {
            let mut p = [point[0] - 0.5, point[1] - 0.5];
            if edge == SampleEdge::Clamp {
                p[0] = p[0].clamp(0.0, (width - 1) as f32);
                p[1] = p[1].clamp(0.0, (height - 1) as f32);
            }
            let base = p.map(f32::floor);
            let fraction = [p[0] - base[0], p[1] - base[1]];
            let mut result = [0.0; 4];
            for (dx, wx) in [(0_i64, 1.0 - fraction[0]), (1, fraction[0])] {
                for (dy, wy) in [(0_i64, 1.0 - fraction[1]), (1, fraction[1])] {
                    let x = base[0] as i64 + dx;
                    let y = base[1] as i64 + dy;
                    if x >= 0 && y >= 0 && x < i64::from(width) && y < i64::from(height) {
                        let sample = pixels[y as usize * width as usize + x as usize];
                        for channel in 0..4 {
                            result[channel] += sample[channel] * wx * wy;
                        }
                    }
                }
            }
            result
        }

        for (width, height) in [(1, 1), (1, 7), (8, 1), (2, 2), (5, 9), (15, 13)] {
            let pixels: Vec<_> = (0..width * height)
                .map(|i| {
                    let v = (avalanche(i) & 0xffff) as f32 / 65535.0;
                    [v, -0.0, 1.0 - v, v * 0.5]
                })
                .collect();
            let mut points = vec![
                [-0.0, 0.0],
                [0.5, 0.5],
                [-2.25, 2.75],
                [width as f32 - 0.5, height as f32 - 0.5],
                [width as f32 + 1.0, height as f32 + 1.0],
                [f32::NAN, 0.5],
                [f32::NEG_INFINITY, 0.5],
            ];
            // Include all pixel centers, quarter-pixel positions, and out-of-bounds neighbors.
            for y in -2..(height as i32 * 4 + 3) {
                for x in -2..(width as i32 * 4 + 3) {
                    points.push([x as f32 / 4.0, y as f32 / 4.0]);
                }
            }
            for edge in [SampleEdge::Transparent, SampleEdge::Clamp] {
                for &point in &points {
                    assert_eq!(
                        bilinear(&pixels, width, height, point, edge).map(f32::to_bits),
                        original(&pixels, width, height, point, edge).map(f32::to_bits),
                        "{width}x{height} {point:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn bilinear_transparent_and_clamp_edges_preserve_premultiplication() {
        let source = [[0.25, 0.0, 0.0, 0.5]];
        assert_eq!(
            bilinear(&source, 1, 1, [0.0, 0.5], SampleEdge::Transparent),
            [0.125, 0.0, 0.0, 0.25]
        );
        assert_eq!(
            bilinear(&source, 1, 1, [0.0, 0.5], SampleEdge::Clamp),
            source[0]
        );
    }
}
