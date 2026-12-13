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
    let mut cases = vec![
        (0.0, 0.0),
        (-0.0, -0.0),
        (-0.0, 0.0),
        (0.0, -0.0),
        (-0.0, -1.0),
        (1.0, -1.0),
        (1.0, f64::EPSILON / 2.0),
        (1.0, -f64::EPSILON / 2.0),
        (f64::MIN_POSITIVE, f64::MIN_POSITIVE),
        (f64::MAX, -f64::MAX),
        (f64::from_bits(1.0f64.to_bits() + 1), f64::EPSILON / 2.0),
        (f64::from_bits(1.0f64.to_bits() + 1), -f64::EPSILON / 4.0),
    ];
    if production {
        // Exercise every cancellation distance, including shifts across the limb boundary.
        for bit in 0..52 {
            let a = f64::from_bits(1.0_f64.to_bits() + (1_u64 << bit));
            cases.extend([(a, -1.0), (-a, 1.0), (-1.0, a), (1.0, -a)]);
        }
    }
    // Random signs, widely separated exponents and cancellation of adjacent magnitudes.
    for _ in 0..100_000 {
        let a = ((900 + next() % 251) << 52) | (next() & ((1u64 << 52) - 1)) | ((next() & 1) << 63);
        let b = ((900 + next() % 251) << 52) | (next() & ((1u64 << 52) - 1)) | ((next() & 1) << 63);
        cases.push((f64::from_bits(a), f64::from_bits(b)));
        let c = (1023u64 << 52) | (next() & ((1u64 << 52) - 2));
        cases.push((f64::from_bits(c), -f64::from_bits(c + 1)));
        cases.push((
            f64::from_bits(c),
            f64::from_bits((970u64 << 52) | (next() & ((1u64 << 52) - 1))),
        ));
    }
    // Exercise every alignment shift, including shifts beyond the two-limb width,
    // for both signs near the normal exponent boundaries and adjacent mantissas.
    for exponent in [1u64, 2, 50, 900, 1023, 1800, 2045] {
        for shift in 0..=100u64 {
            if exponent <= shift {
                continue;
            }
            for fraction in [0u64, 1, (1u64 << 52) - 1] {
                let a = f64::from_bits((exponent << 52) | fraction);
                let b = f64::from_bits(((exponent - shift) << 52) | fraction);
                for (left, right) in [(a, b), (a, -b), (-a, b), (-a, -b)] {
                    let sum = left + right;
                    if sum == 0.0 || sum.is_normal() {
                        cases.push((left, right));
                    }
                }
            }
        }
    }
    let mut words = Vec::<[u32; 4]>::with_capacity(cases.len());
    let mut expected = Vec::<u64>::with_capacity(cases.len());
    for &(a, b) in &cases {
        let value = a + b;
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
        driver::production_shader("fadd")?
    } else {
        include_str!("../binary64_add_probe.wgsl").to_owned()
    };
    driver::verify("add", &cases, &words, &expected, shader)
}
