//! Research-only integer binary64 ratio on a native GPU; not a production rasterizer.

#[cfg(feature = "gpu")]
#[path = "binary64/readback.rs"]
mod readback;
#[cfg(feature = "gpu")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut state = 0xe813_1a2b_d045_29a1u64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut cases = vec![
        (0.0, 1.0),
        (1.0, 1.0),
        (0.5, 1.0),
        (f64::MIN_POSITIVE, 1.0),
        (f64::MIN_POSITIVE, 0.5),
        (f64::MAX, 1.0),
        (4.0, f64::MAX),
        (f64::from_bits(1.0f64.to_bits() - 1), 1.0),
    ];
    // Values span a wider exponent range than the current Q54 edge-ratio domain.
    for _ in 0..100_000 {
        let left = f64::from_bits(((900 + next() % 251) << 52) | (next() & ((1u64 << 52) - 1)));
        let right = f64::from_bits(((900 + next() % 251) << 52) | (next() & ((1u64 << 52) - 1)));
        cases.push((left.min(right), left.max(right)));
        cases.push((left.max(right), left.min(right)));
    }
    // Equal-exponent and adjacent mantissas stress normalization and quotient rounding.
    for _ in 0..10_000 {
        let base = (1023u64 << 52) | (next() & ((1u64 << 52) - 2));
        cases.push((f64::from_bits(base), f64::from_bits(base + 1)));
    }
    let random_count = cases.len();
    // Generate covered pixel-center edge ratios using the CPU viewport and edge operation order.
    let edge = |a: [f64; 2], b: [f64; 2], p: [f64; 2]| {
        (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
    };
    for _ in 0..40_000 {
        let width = (next() % 4096 + 1) as u32;
        let max_height = (8_388_608 / width).min(4096);
        let height = (next() % u64::from(max_height) + 1) as u32;
        let mut screen = [[0.0; 2]; 3];
        for vertex in &mut screen {
            let exponent = 95 + (next() % 33) as u32;
            let w = f32::from_bits(exponent << 23);
            let component = |random: u64| ((random as u32 as i32) as f32) / i32::MAX as f32;
            let x = (component(next()) * w).clamp(-w, w);
            let y = (component(next()) * w).clamp(-w, w);
            *vertex = [
                f64::from(width) * (f64::from(x) / f64::from(w) + 1.0) * 0.5,
                f64::from(height) * (1.0 - f64::from(y) / f64::from(w)) * 0.5,
            ];
        }
        let mut area = edge(screen[0], screen[1], screen[2]);
        if area == 0.0 {
            continue;
        }
        if area < 0.0 {
            screen.swap(1, 2);
            area = edge(screen[0], screen[1], screen[2]);
        }
        let p = [
            (next() % u64::from(width)) as f64 + 0.5,
            (next() % u64::from(height)) as f64 + 0.5,
        ];
        let edges = [
            edge(screen[1], screen[2], p),
            edge(screen[2], screen[0], p),
            edge(screen[0], screen[1], p),
        ];
        if edges.iter().all(|&v| v >= 0.0) {
            // Match the probe contract's canonical positive zero for an edge hit.
            cases.extend(
                edges.map(|numerator| (if numerator == 0.0 { 0.0 } else { numerator }, area)),
            );
        }
    }
    let projected_edge_count = cases.len() - random_count;
    assert!(projected_edge_count >= 3_000, "too few covered edge ratios");
    let mut words = Vec::<[u32; 4]>::with_capacity(cases.len());
    let mut expected = Vec::<u64>::with_capacity(cases.len());
    for &(a, b) in &cases {
        // The WGSL routine deliberately excludes negative, subnormal and nonfinite cases.
        assert!((a == 0.0 || (a.is_normal() && a > 0.0)) && b.is_normal() && b > 0.0);
        let quotient = a / b;
        assert!((a == 0.0 && quotient == 0.0) || quotient.is_normal());
        let (x, y) = (a.to_bits(), b.to_bits());
        words.push([x as u32, (x >> 32) as u32, y as u32, (y >> 32) as u32]);
        expected.push(quotient.to_bits());
    }
    assert_eq!(cases.len(), words.len());
    assert_eq!(cases.len(), expected.len());
    let (adapter, run) = readback::setup::<u64>("ratio", &words)?;
    let shader = include_str!("binary64_ratio_probe.wgsl");
    let actual = run(shader.into())?;
    let mismatches = readback::mismatches(&actual, &expected, 5, |i, actual, expected| {
        eprintln!("{i}: {:?}: {actual:016x} != {expected:016x}", cases[i]);
    });
    println!(
        "adapter={:?} cases={} projected_edge_ratios={projected_edge_count} mismatches={mismatches}",
        adapter.get_info(),
        cases.len()
    );
    if mismatches != 0 {
        return Err("binary64 division mismatch".into());
    }
    // Removing rounding must be detected, proving that tests exercise the discarded tail.
    let negative = run(shader.replace(
        "if guard && ((remainder.lo",
        "if false && guard && ((remainder.lo",
    ))?;
    let rejected = negative
        .iter()
        .zip(&expected)
        .filter(|(a, b)| a != b)
        .count();
    println!("truncation_negative_mismatches={rejected}");
    if rejected == 0 {
        return Err("negative control unexpectedly passed".into());
    }
    Ok(())
}

#[cfg(not(feature = "gpu"))]
fn main() {
    eprintln!("requires gpu feature");
}
