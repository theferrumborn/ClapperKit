// Regression tests exercise public APIs so architecture dispatch cannot bypass the check.
use half::f16;
use half::slice::HalfFloatSliceExt;

#[test]
fn ieee_binary16_rounding_subnormals_and_overflow() {
    // Binary powers are exactly representable, making each ties-to-even expectation explicit.
    let unit = 2.0_f32.powi(-24);
    let cases = [
        (0.0, 0x0000), (-0.0, 0x8000), (unit, 0x0001),
        (1023.0 * unit, 0x03ff), (2.0_f32.powi(-14), 0x0400),
        (0.5 * unit, 0x0000), (-0.5 * unit, 0x8000),
        (1.5 * unit, 0x0002), (2.5 * unit, 0x0002),
        (1.0 + 2.0_f32.powi(-11), 0x3c00),
        (1.0 + 3.0 * 2.0_f32.powi(-11), 0x3c02),
        (65504.0, 0x7bff), (65520.0, 0x7c00), (-65520.0, 0xfc00),
    ];
    for (value, expected) in cases {
        assert_eq!(f16::from_f32(value).to_bits(), expected, "input {value:?}");
        assert_eq!(f16::from_f64(f64::from(value)).to_bits(), expected, "f64 input {value:?}");
    }
    let above_tie = f32::from_bits((0.5 * unit).to_bits() + 1);
    assert_eq!(f16::from_f32(above_tie).to_bits(), 0x0001);
}

#[test]
fn every_finite_half_pattern_roundtrips_exactly() {
    // Exhaustive 16-bit coverage includes both signs, all normals/subnormals and signed zero.
    for bits in 0_u16..=u16::MAX {
        let value = f16::from_bits(bits);
        if value.is_finite() {
            assert_eq!(f16::from_f32(value.to_f32()).to_bits(), bits);
            assert_eq!(f16::from_f64(value.to_f64()).to_bits(), bits);
        } else if value.is_nan() {
            assert!(value.to_f32().is_nan());
            assert!(value.to_f64().is_nan());
            assert!(f16::from_f32(value.to_f32()).is_nan());
            assert!(f16::from_f64(value.to_f64()).is_nan());
        } else {
            assert_eq!(f16::from_f32(value.to_f32()).to_bits(), bits);
            assert_eq!(f16::from_f64(value.to_f64()).to_bits(), bits);
        }
    }
    assert_eq!(f16::from_bits(0x8000).to_f32().to_bits(), (-0.0_f32).to_bits());
    assert_eq!(f16::from_bits(0x8000).to_f64().to_bits(), (-0.0_f64).to_bits());
}

#[test]
fn nan_infinity_and_arithmetic_keep_ieee_classification() {
    // NaN payload canonicalization is allowed; sign/exponent classification must remain valid.
    for input in [f32::INFINITY, f32::NEG_INFINITY] {
        let expected = if input.is_sign_negative() { 0xfc00 } else { 0x7c00 };
        assert_eq!(f16::from_f32(input).to_bits(), expected);
        assert_eq!(f16::from_f64(f64::from(input)).to_bits(), expected);
    }
    for bits in [0x7fc00000, 0x7f800001, 0xffc00001, 0xff800001] {
        assert!(f16::from_f32(f32::from_bits(bits)).is_nan());
    }
    for bits in [0x7ff8000000000000, 0x7ff0000000000001, 0xfff8000000000001] {
        assert!(f16::from_f64(f64::from_bits(bits)).is_nan());
    }
    let two = f16::from_f32(2.0);
    let three = f16::from_f32(3.0);
    assert_eq!((two + three).to_f32(), 5.0);
    assert_eq!((three - two).to_f32(), 1.0);
    assert_eq!((two * three).to_f32(), 6.0);
    assert_eq!((three / two).to_f32(), 1.5);
    assert_eq!([two, three, f16::from_f32(4.0)].into_iter().product::<f16>().to_f32(), 24.0);
    assert_eq!([two, three, f16::from_f32(4.0)].into_iter().sum::<f16>().to_f32(), 9.0);
}

#[test]
fn slice_conversion_covers_vector_widths_and_tails() {
    // Seventeen entries exercise x8, x4 and scalar-tail interfaces with exact expected bits.
    let inputs = [0.0_f32, -0.0, 1.0, -2.0, 0.5, 3.0, 4.0, 8.0, 16.0,
        2.0_f32.powi(-24), 2.0_f32.powi(-14), 65504.0, f32::INFINITY,
        f32::NEG_INFINITY, 1.0 + 2.0_f32.powi(-11), 1.0 + 3.0 * 2.0_f32.powi(-11), -0.5];
    let expected = [0x0000, 0x8000, 0x3c00, 0xc000, 0x3800, 0x4200, 0x4400, 0x4800,
        0x4c00, 0x0001, 0x0400, 0x7bff, 0x7c00, 0xfc00, 0x3c00, 0x3c02, 0xb800];
    let mut halves = [f16::ZERO; 17];
    halves.convert_from_f32_slice(&inputs);
    assert_eq!(halves.map(f16::to_bits), expected);
    let inputs64 = inputs.map(f64::from);
    halves.convert_from_f64_slice(&inputs64);
    assert_eq!(halves.map(f16::to_bits), expected);
    let mut output32 = [0.0_f32; 17];
    let mut output64 = [0.0_f64; 17];
    halves.convert_to_f32_slice(&mut output32);
    halves.convert_to_f64_slice(&mut output64);
    for index in 0..17 {
        assert_eq!(output32[index].to_bits(), halves[index].to_f32().to_bits());
        assert_eq!(output64[index].to_bits(), halves[index].to_f64().to_bits());
    }
}

#[cfg(target_arch = "aarch64")]
#[test]
fn aarch64_f64_conversion_uses_direct_portable_rounding() {
    // An intermediate f32 cast would erase the offset above this exact half-way point.
    let midpoint = 1.0_f64 + 2.0_f64.powi(-11);
    let above = midpoint + 2.0_f64.powi(-40);
    let below = midpoint - 2.0_f64.powi(-40);
    assert_eq!(f16::from_f64(above).to_bits(), 0x3c01);
    assert_eq!(f16::from_f64(below).to_bits(), 0x3c00);
    let underflow_midpoint = 2.0_f64.powi(-25);
    assert_eq!(f16::from_f64(underflow_midpoint + 2.0_f64.powi(-70)).to_bits(), 0x0001);
    assert_eq!(f16::from_f64(underflow_midpoint - 2.0_f64.powi(-70)).to_bits(), 0x0000);
    let normal_midpoint = 1023.5 * 2.0_f64.powi(-24);
    assert_eq!(f16::from_f64(normal_midpoint - 2.0_f64.powi(-60)).to_bits(), 0x03ff);
    assert_eq!(f16::from_f64(normal_midpoint + 2.0_f64.powi(-60)).to_bits(), 0x0400);
    let mut halves = [f16::ZERO; 9];
    halves.convert_from_f64_slice(&[above; 9]);
    assert_eq!(halves.map(f16::to_bits), [0x3c01; 9]);
}
