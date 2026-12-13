//! Pinned sRGB byte decoding and exact integer palette classification.
//!
//! These helpers define the new indexed/palette path only. Legacy arbitrary-float
//! color transfer keeps its existing implementation and rendering behavior.

/// Include this identity in render fingerprints whenever this table is used.
pub const PALETTE_LUT_VERSION: &str = "srgb8-linear-rgb15-v1";

/// Straight-linear f32 bit patterns for the standard sRGB byte transfer curve.
// The literals pin correctly rounded f32 values from f64 evaluation of the chosen
// sRGB curve. Runtime CPU and GPU preparation never evaluate a power per entry.
pub const SRGB8_LINEAR_BITS: [u32; 256] = [
    0x00000000, 0x399f22b4, 0x3a1f22b4, 0x3a6eb40e, 0x3a9f22b4, 0x3ac6eb61, 0x3aeeb40e, 0x3b0b3e5d,
    0x3b1f22b4, 0x3b33070a, 0x3b46eb61, 0x3b5b518e, 0x3b70f18f, 0x3b83e1c6, 0x3b8fe616, 0x3b9c87fd,
    0x3ba9c9b6, 0x3bb7ad6f, 0x3bc6354a, 0x3bd56360, 0x3be539c1, 0x3bf5ba71, 0x3c0373b6, 0x3c0c6153,
    0x3c15a705, 0x3c1f45be, 0x3c293e6b, 0x3c3391f7, 0x3c3e4149, 0x3c494d44, 0x3c54b6c9, 0x3c607eb4,
    0x3c6ca5df, 0x3c792d22, 0x3c830aa9, 0x3c89af9f, 0x3c9085dc, 0x3c978dc6, 0x3c9ec7c2, 0x3ca63433,
    0x3cadd37d, 0x3cb5a602, 0x3cbdac21, 0x3cc5e63a, 0x3cce54ac, 0x3cd6f7d5, 0x3cdfd010, 0x3ce8ddba,
    0x3cf2212d, 0x3cfb9ac3, 0x3d02a56a, 0x3d0798dd, 0x3d0ca7e6, 0x3d11d2af, 0x3d171964, 0x3d1c7c30,
    0x3d21fb3c, 0x3d2796b2, 0x3d2d4ebb, 0x3d332381, 0x3d39152b, 0x3d3f23e4, 0x3d454fd2, 0x3d4b991d,
    0x3d51ffec, 0x3d588468, 0x3d5f26b6, 0x3d65e6fd, 0x3d6cc563, 0x3d73c20e, 0x3d7add24, 0x3d810b65,
    0x3d84b793, 0x3d88732e, 0x3d8c3e48, 0x3d9018f4, 0x3d940344, 0x3d97fd49, 0x3d9c0715, 0x3da020ba,
    0x3da44a4a, 0x3da883d6, 0x3daccd6f, 0x3db12727, 0x3db5910f, 0x3dba0b38, 0x3dbe95b3, 0x3dc33090,
    0x3dc7dbe0, 0x3dcc97b4, 0x3dd1641d, 0x3dd6412b, 0x3ddb2eee, 0x3de02d76, 0x3de53cd4, 0x3dea5d18,
    0x3def8e51, 0x3df4d090, 0x3dfa23e5, 0x3dff885e, 0x3e027f06, 0x3e05427f, 0x3e080ea2, 0x3e0ae377,
    0x3e0dc104, 0x3e10a753, 0x3e13966a, 0x3e168e51, 0x3e198f0f, 0x3e1c98ac, 0x3e1fab30, 0x3e22c6a1,
    0x3e25eb07, 0x3e29186a, 0x3e2c4ed0, 0x3e2f8e42, 0x3e32d6c5, 0x3e362862, 0x3e39831f, 0x3e3ce703,
    0x3e405417, 0x3e43ca60, 0x3e4749e6, 0x3e4ad2af, 0x3e4e64c3, 0x3e520029, 0x3e55a4e7, 0x3e595305,
    0x3e5d0a89, 0x3e60cb7a, 0x3e6495df, 0x3e6869be, 0x3e6c471f, 0x3e702e07, 0x3e741e7e, 0x3e78188b,
    0x3e7c1c33, 0x3e8014bf, 0x3e822039, 0x3e84308b, 0x3e8645b8, 0x3e885fc3, 0x3e8a7eb0, 0x3e8ca281,
    0x3e8ecb3b, 0x3e90f8df, 0x3e932b72, 0x3e9562f6, 0x3e979f6f, 0x3e99e0e0, 0x3e9c274c, 0x3e9e72b6,
    0x3ea0c321, 0x3ea31890, 0x3ea57307, 0x3ea7d288, 0x3eaa3716, 0x3eaca0b6, 0x3eaf0f68, 0x3eb18332,
    0x3eb3fc15, 0x3eb67a14, 0x3eb8fd34, 0x3ebb8576, 0x3ebe12de, 0x3ec0a56e, 0x3ec33d2a, 0x3ec5da14,
    0x3ec87c30, 0x3ecb2380, 0x3ecdd008, 0x3ed081ca, 0x3ed338c9, 0x3ed5f508, 0x3ed8b68a, 0x3edb7d52,
    0x3ede4963, 0x3ee11abf, 0x3ee3f169, 0x3ee6cd65, 0x3ee9aeb5, 0x3eec955b, 0x3eef815c, 0x3ef272b8,
    0x3ef56974, 0x3ef86593, 0x3efb6716, 0x3efe6e00, 0x3f00bd2b, 0x3f02460c, 0x3f03d1a5, 0x3f055ff7,
    0x3f06f104, 0x3f0884cd, 0x3f0a1b54, 0x3f0bb499, 0x3f0d509f, 0x3f0eef65, 0x3f1090ef, 0x3f12353d,
    0x3f13dc50, 0x3f15862a, 0x3f1732cc, 0x3f18e237, 0x3f1a946e, 0x3f1c4970, 0x3f1e0140, 0x3f1fbbde,
    0x3f21794d, 0x3f23398c, 0x3f24fc9f, 0x3f26c285, 0x3f288b41, 0x3f2a56d2, 0x3f2c253c, 0x3f2df67f,
    0x3f2fca9c, 0x3f31a194, 0x3f337b6a, 0x3f35581d, 0x3f3737b0, 0x3f391a24, 0x3f3aff7a, 0x3f3ce7b2,
    0x3f3ed2cf, 0x3f40c0d2, 0x3f42b1bc, 0x3f44a58e, 0x3f469c49, 0x3f4895ef, 0x3f4a9280, 0x3f4c91ff,
    0x3f4e946c, 0x3f5099c9, 0x3f52a216, 0x3f54ad56, 0x3f56bb88, 0x3f58ccaf, 0x3f5ae0cc, 0x3f5cf7df,
    0x3f5f11ea, 0x3f612eef, 0x3f634eee, 0x3f6571e9, 0x3f6797e0, 0x3f69c0d5, 0x3f6becca, 0x3f6e1bbf,
    0x3f704db5, 0x3f7282ae, 0x3f74baab, 0x3f76f5ae, 0x3f7933b6, 0x3f7b74c6, 0x3f7db8de, 0x3f800000,
];

/// Exact half-up Q15 values derived from the corresponding pinned f32 bits.
pub const SRGB8_RGB15: [u16; 256] = [
    0, 10, 20, 30, 40, 50, 60, 70, 80, 90, 99, 110, 120, 132, 144, 157, 170, 184, 198, 213, 229,
    246, 263, 281, 299, 319, 338, 359, 380, 403, 425, 449, 473, 498, 524, 551, 578, 606, 635, 665,
    695, 727, 759, 792, 825, 860, 895, 931, 968, 1006, 1045, 1085, 1125, 1167, 1209, 1252, 1296,
    1341, 1386, 1433, 1481, 1529, 1578, 1629, 1680, 1732, 1785, 1839, 1894, 1950, 2007, 2065, 2123,
    2183, 2244, 2305, 2368, 2432, 2496, 2562, 2629, 2696, 2765, 2834, 2905, 2977, 3049, 3123, 3198,
    3273, 3350, 3428, 3507, 3587, 3668, 3750, 3833, 3917, 4002, 4088, 4176, 4264, 4354, 4444, 4536,
    4629, 4723, 4818, 4914, 5011, 5109, 5209, 5309, 5411, 5514, 5618, 5723, 5829, 5936, 6045, 6154,
    6265, 6377, 6490, 6604, 6720, 6836, 6954, 7073, 7193, 7315, 7437, 7561, 7686, 7812, 7939, 8067,
    8197, 8328, 8460, 8593, 8728, 8863, 9000, 9139, 9278, 9419, 9560, 9704, 9848, 9994, 10140,
    10288, 10438, 10588, 10740, 10893, 11048, 11204, 11360, 11519, 11678, 11839, 12001, 12164,
    12329, 12495, 12662, 12831, 13000, 13172, 13344, 13518, 13693, 13869, 14047, 14226, 14406,
    14588, 14771, 14955, 15141, 15328, 15516, 15706, 15897, 16089, 16283, 16478, 16675, 16872,
    17071, 17272, 17474, 17677, 17882, 18088, 18295, 18504, 18714, 18926, 19138, 19353, 19569,
    19786, 20004, 20224, 20445, 20668, 20892, 21118, 21345, 21573, 21803, 22034, 22267, 22501,
    22736, 22973, 23211, 23451, 23692, 23935, 24179, 24425, 24672, 24920, 25170, 25421, 25674,
    25928, 26184, 26441, 26700, 26960, 27222, 27485, 27749, 28016, 28283, 28552, 28823, 29095,
    29368, 29643, 29920, 30197, 30477, 30758, 31040, 31324, 31610, 31897, 32185, 32475, 32767,
];

/// Decode one declared straight-sRGB byte with the pinned palette transfer.
#[inline]
pub const fn srgb8_linear(code: u8) -> f32 {
    f32::from_bits(SRGB8_LINEAR_BITS[code as usize])
}

/// Clamp a finite represented f32 to [0,1] and round its exact value to Q15.
///
/// The result is `floor(clamp(value,0,1)*32767+0.5)` using exact real
/// intermediates. Nonfinite values return None instead of selecting a color.
#[inline]
pub const fn linear_f32_to_q15(value: f32) -> Option<u16> {
    let bits = value.to_bits();
    let exponent = (bits >> 23) & 0xff;
    if exponent == 0xff {
        return None;
    }
    if bits & 0x8000_0000 != 0 || exponent <= 110 {
        // Even the largest exponent-110 value is below the first half-step.
        return Some(0);
    }
    if bits >= 0x3f80_0000 {
        return Some(32767);
    }
    let mantissa = ((bits & 0x007f_ffff) | 0x0080_0000) as u64;
    let shift = 150 - exponent;
    // Positive inputs below one now have shift 24..=39. The complete product
    // plus rounding bit needs fewer than 40 bits and is exact in u64.
    Some(((mantissa * 32767 + (1_u64 << (shift - 1))) >> shift) as u16)
}

/// Convert straight linear RGB, rejecting any nonfinite channel.
#[inline]
pub fn linear_rgb_to_q15(rgb: [f32; 3]) -> Option<[u16; 3]> {
    Some([
        linear_f32_to_q15(rgb[0])?,
        linear_f32_to_q15(rgb[1])?,
        linear_f32_to_q15(rgb[2])?,
    ])
}

/// Squared Euclidean distance on the admitted 15-bit linear RGB grid.
///
/// Each channel must be in 0..=32767. Invalid internal Q15 data panics instead
/// of silently wrapping the distance and choosing an unrelated palette entry.
#[inline]
pub fn rgb15_distance(a: [u16; 3], b: [u16; 3]) -> u32 {
    assert!(a.into_iter().chain(b).all(|channel| channel <= 32767));
    let dr = i32::from(a[0]) - i32::from(b[0]);
    let dg = i32::from(a[1]) - i32::from(b[1]);
    let db = i32::from(a[2]) - i32::from(b[2]);
    // Each signed square fits i32, while their sum can exceed i32::MAX.
    (dr * dr) as u32 + (dg * dg) as u32 + (db * db) as u32
}

/// Select the lowest declared index at the minimum Q15 distance.
///
/// An empty palette returns None. All input channels obey rgb15_distance's
/// admitted Q15 range; palette cycling happens after this base-index search.
pub fn nearest_rgb15(rgb: [u16; 3], palette: &[[u16; 3]]) -> Option<usize> {
    let mut best = None;
    let mut best_distance = u32::MAX;
    for (index, &candidate) in palette.iter().enumerate() {
        let distance = rgb15_distance(rgb, candidate);
        if distance < best_distance {
            // A strict comparison leaves equal-distance duplicates at index zero
            // or the earliest matching declaration, never at a cycled position.
            best = Some(index);
            best_distance = distance;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exact_f64_oracle(value: f32) -> Option<u16> {
        if !value.is_finite() {
            return None;
        }
        // f32 contributes at most 24 significant bits, multiplication by 32767
        // at most 39. For every nonzero-result input, adding one half still fits
        // f64 exactly; smaller inputs cannot cross the first half-step.
        Some((f64::from(value).clamp(0.0, 1.0) * 32767.0 + 0.5).floor() as u16)
    }

    fn two_word_shader_oracle(value: f32) -> Option<u16> {
        let bits = value.to_bits();
        let exponent = (bits >> 23) & 255;
        if exponent == 255 {
            return None;
        }
        if bits & 0x8000_0000 != 0 || exponent <= 110 {
            return Some(0);
        }
        if bits >= 0x3f80_0000 {
            return Some(32767);
        }
        let mantissa = (bits & 0x007f_ffff) | 0x0080_0000;
        // Mirror the WGSL two-word multiply without calling the u64 production
        // converter, including explicit carry and guarded 32-bit shifts.
        let low_part = (mantissa & 65535) * 32767;
        let high_part = (mantissa >> 16) * 32767;
        let mut low = low_part.wrapping_add(high_part << 16);
        let mut high = (high_part >> 16) + u32::from(low < low_part);
        let shift = 150 - exponent;
        if shift - 1 < 32 {
            let rounded = low.wrapping_add(1 << (shift - 1));
            high += u32::from(rounded < low);
            low = rounded;
        } else {
            high += 1 << (shift - 33);
        }
        let result = if shift < 32 {
            (low >> shift) | (high << (32 - shift))
        } else if shift == 32 {
            high
        } else {
            high >> (shift - 32)
        };
        Some(result as u16)
    }

    fn assert_conversion(bits: u32) {
        let value = f32::from_bits(bits);
        let expected = exact_f64_oracle(value);
        assert_eq!(linear_f32_to_q15(value), expected, "CPU bits {bits:08x}");
        assert_eq!(
            two_word_shader_oracle(value),
            expected,
            "GPU bits {bits:08x}"
        );
    }

    #[test]
    fn exact_q15_handles_clamping_nonfinite_and_halfway_edges() {
        for bits in [
            0,
            1,
            0x007f_ffff,
            0x0080_0000,
            0x8000_0000,
            0x8000_0001,
            0xbf00_0000,
            0xff7f_ffff,
            0x3eff_ffff,
            0x3f00_0000,
            0x3f00_0001,
            0x3f7f_ffff,
            0x3f80_0000,
            0x3f80_0001,
            0x7f7f_ffff,
            0x7f80_0000,
            0xff80_0000,
            0x7fc0_0000,
            0xffc0_0000,
            0x7f80_0001,
        ] {
            assert_conversion(bits);
        }
        assert_eq!(linear_f32_to_q15(f32::from_bits(0x3eff_ffff)), Some(16383));
        assert_eq!(linear_f32_to_q15(0.5), Some(16384));
        assert_eq!(linear_f32_to_q15(f32::from_bits(0x3f00_0001)), Some(16384));
        for exponent in 1..=254 {
            for fraction in [0, 1, 0x003f_ffff, 0x0040_0000, 0x007f_fffe, 0x007f_ffff] {
                let bits = (exponent << 23) | fraction;
                assert_conversion(bits);
                assert_conversion(bits | 0x8000_0000);
            }
        }
    }

    #[test]
    fn exact_q15_matches_every_halfstep_and_deterministic_random_bits() {
        for step in 0..32767 {
            let midpoint = ((f64::from(step) + 0.5) / 32767.0) as f32;
            for bits in [
                midpoint.to_bits() - 1,
                midpoint.to_bits(),
                midpoint.to_bits() + 1,
            ] {
                assert_conversion(bits);
            }
        }
        let mut state = 0x47b6_b171_u32;
        for _ in 0..1_000_000 {
            // A fixed full-period generator makes failures reproduce without a
            // runtime dependency or an entropy source on the host filesystem.
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            assert_conversion(state);
        }
    }

    #[test]
    fn pinned_srgb_table_matches_independent_curve_and_exact_rgb15() {
        assert_eq!(SRGB8_LINEAR_BITS[0], 0);
        assert_eq!(SRGB8_LINEAR_BITS[255], 1.0_f32.to_bits());
        for code in 0_u16..=255 {
            let value = srgb8_linear(code as u8);
            let c = f64::from(code);
            // Algebraically reduce the byte normalization and use exp/ln instead
            // of the generator's powf to independently evaluate the same curve.
            let reference = if code <= 10 {
                c / 3294.6
            } else {
                (2.4 * ((c + 14.025) / 269.025).ln()).exp()
            };
            let next = f64::from(f32::from_bits(value.to_bits() + 1));
            let tolerance = (next - f64::from(value)) * 0.5 + 2e-15;
            assert!(
                (f64::from(value) - reference).abs() <= tolerance,
                "code {code}"
            );
            assert_eq!(
                Some(SRGB8_RGB15[usize::from(code)]),
                exact_f64_oracle(value)
            );
            if code > 0 {
                assert!(
                    SRGB8_LINEAR_BITS[usize::from(code)] > SRGB8_LINEAR_BITS[usize::from(code - 1)]
                );
                assert!(SRGB8_RGB15[usize::from(code)] >= SRGB8_RGB15[usize::from(code - 1)]);
            }
        }
    }

    #[test]
    fn integer_distance_and_declared_order_ties_are_explicit() {
        assert_eq!(rgb15_distance([0; 3], [32767; 3]), 3_221_028_867);
        assert_eq!(rgb15_distance([1, 2, 3], [3, 4, 7]), 24);
        let palette = [[0, 0, 0], [2, 0, 0], [0, 0, 0], [32767; 3]];
        assert_eq!(nearest_rgb15([1, 0, 0], &palette), Some(0));
        assert_eq!(nearest_rgb15([2, 0, 0], &palette), Some(1));
        assert_eq!(nearest_rgb15([32767; 3], &palette), Some(3));
        assert_eq!(nearest_rgb15([0; 3], &[]), None);
        assert_eq!(linear_rgb_to_q15([0.0, 0.5, 1.0]), Some([0, 16384, 32767]));
        assert_eq!(linear_rgb_to_q15([0.0, f32::NAN, 1.0]), None);
    }

    #[test]
    #[should_panic]
    fn invalid_integer_channels_do_not_wrap_distance() {
        let _ = rgb15_distance([65535; 3], [0; 3]);
    }
}
