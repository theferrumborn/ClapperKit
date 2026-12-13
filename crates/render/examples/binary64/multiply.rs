#[path = "driver.rs"]
mod driver;
pub fn check(production: bool) -> Result<(), Box<dyn std::error::Error>> {
    let mut state = 0x7391_a2bc_d942_e651u64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    // Signed-zero and normal exponent/mantissa boundaries, with ties and carries.
    let mut cases = vec![
        (0.0, 1.0),
        (-0.0, 1.0),
        (0.0, -1.0),
        (-0.0, -1.0),
        (1.0, 1.0),
        (-1.0, 1.0),
        (f64::MIN_POSITIVE, 1.0),
        (f64::MAX, 1.0),
    ];
    if production {
        cases.extend([
            // Normal inputs can underflow to signed zero, including an exact tie.
            (1.0e-200, 1.0e-200),
            (-1.0e-200, 1.0e-200),
            (1.0e-200, -1.0e-200),
            (-1.0e-200, -1.0e-200),
            (f64::MIN_POSITIVE, f64::from_bits(970u64 << 52)),
            (-f64::MIN_POSITIVE, f64::from_bits(970u64 << 52)),
            (f64::MIN_POSITIVE, f64::from_bits((970u64 << 52) - 1)),
            (-f64::MIN_POSITIVE, f64::from_bits((970u64 << 52) - 1)),
        ]);
    }
    cases.push((
        f64::from_bits(1.0f64.to_bits() + 1),
        f64::from_bits(1.0f64.to_bits() + 1),
    ));
    if production {
        // Biased exponents sum to 971 exactly at the half-minimum-subnormal tie.
        for e in 1u64..=970 {
            let a = f64::from_bits(e << 52);
            let b = f64::from_bits((971 - e) << 52);
            for m in [b, f64::from_bits(b.to_bits() - 1)] {
                if m.is_normal() {
                    cases.extend([(a, m), (-a, m), (a, -m), (-a, -m)]);
                }
            }
        }
    }
    for _ in 0..150_000 {
        let a =
            ((500 + next() % 1047) << 52) | (next() & ((1u64 << 52) - 1)) | ((next() & 1) << 63);
        let b =
            ((500 + next() % 1047) << 52) | (next() & ((1u64 << 52) - 1)) | ((next() & 1) << 63);
        let (a, b) = (f64::from_bits(a), f64::from_bits(b));
        let value = a * b;
        if value.is_normal() {
            cases.push((a, b));
        }
    }
    // Adjacent representable inputs and extreme output exponents expose rounding carries.
    for exponent in [1u64, 2, 500, 1022, 1023, 1024, 1500, 2045, 2046] {
        for other in [1u64, 2, 500, 1022, 1023, 1024, 1500, 2045, 2046] {
            for x in [
                0u64,
                1,
                2,
                (1u64 << 51) - 1,
                (1u64 << 52) - 2,
                (1u64 << 52) - 1,
            ] {
                for y in [0u64, 1, (1u64 << 51), (1u64 << 52) - 1] {
                    let a = f64::from_bits((exponent << 52) | x);
                    let b = f64::from_bits((other << 52) | y);
                    // Exercise every normal-operand pair that rounds to zero or a normal result.
                    let value = a * b;
                    if (production && value == 0.0) || value.is_normal() {
                        cases.extend([(a, b), (-a, b), (a, -b), (-a, -b)]);
                    }
                }
            }
        }
    }
    let mut words = Vec::<[u32; 4]>::with_capacity(cases.len());
    let mut expected = Vec::<u64>::with_capacity(cases.len());
    for &(a, b) in &cases {
        let value = a * b;
        assert!(
            (a == 0.0 || a.is_normal())
                && (b == 0.0 || b.is_normal())
                && (value == 0.0 || value.is_normal())
        );
        let (x, y) = (a.to_bits(), b.to_bits());
        words.push([x as u32, (x >> 32) as u32, y as u32, (y >> 32) as u32]);
        expected.push(value.to_bits());
    }

    let shader = if production {
        driver::production_shader("fmul")?
    } else {
        include_str!("../binary64_multiply_probe.wgsl").to_owned()
    };
    driver::verify("multiply", &cases, &words, &expected, shader)
}
