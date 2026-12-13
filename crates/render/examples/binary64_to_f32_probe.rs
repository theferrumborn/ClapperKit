//! Research-only finite binary64 to binary32 conversion on a native GPU.
// This does not integrate the arithmetic into the production renderer.

#[cfg(feature = "gpu")]
#[path = "binary64/readback.rs"]
mod readback;
#[cfg(feature = "gpu")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut cases = vec![
        0.0f64,
        -0.0,
        f64::MIN_POSITIVE,
        -f64::MIN_POSITIVE,
        f64::MAX,
        -f64::MAX,
    ];
    // Enumerate ties and adjacent f64 values around the full f32 exponent range.
    for exponent in 0..=254u32 {
        for mantissa in [0u32, 1, 0x155555, 0x3fffff, 0x7ffffd, 0x7ffffe, 0x7fffff] {
            // The highest finite f32 transitions to infinity, which is checked separately.
            if exponent == 254 && mantissa == 0x7fffff {
                continue;
            }
            let bits = (exponent << 23) | mantissa;
            let left = f64::from(f32::from_bits(bits));
            let right = f64::from(f32::from_bits(bits + 1));
            let midpoint = (left + right) * 0.5;
            for raw in [
                midpoint.to_bits() - 1,
                midpoint.to_bits(),
                midpoint.to_bits() + 1,
            ] {
                let value = f64::from_bits(raw);
                cases.extend([value, -value]);
            }
        }
    }
    // Boundary to infinity and both f64/f32 underflow families are explicit.
    let overflow = f64::from(f32::MAX) + 2.0f64.powi(103);
    for raw in [
        overflow.to_bits() - 1,
        overflow.to_bits(),
        overflow.to_bits() + 1,
    ] {
        let value = f64::from_bits(raw);
        cases.extend([value, -value]);
    }
    let mut random = 0x893c_a725_64ef_019bu64;
    for _ in 0..200_000 {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        // Replace exponent 2047 so only finite inputs enter the shader contract.
        let bits = if (random >> 52) & 0x7ff == 0x7ff {
            random ^ (1u64 << 52)
        } else {
            random
        };
        cases.push(f64::from_bits(bits));
    }
    let words: Vec<[u32; 2]> = cases
        .iter()
        .map(|value| {
            let bits = value.to_bits();
            [bits as u32, (bits >> 32) as u32]
        })
        .collect();
    let expected: Vec<u32> = cases
        .iter()
        .map(|&value| (value as f32).to_bits())
        .collect();
    assert_eq!(cases.len(), words.len());
    assert_eq!(cases.len(), expected.len());
    let (adapter, run) = readback::setup::<u32>("to_f32", &words)?;
    let shader = include_str!("binary64_to_f32_probe.wgsl");
    let actual = run(shader.into())?;
    let mismatches = readback::mismatches(&actual, &expected, 8, |i, got, want| {
        eprintln!("{i}: {:016x}: {got:08x} != {want:08x}", cases[i].to_bits());
    });
    println!(
        "adapter={:?} cases={} mismatches={mismatches}",
        adapter.get_info(),
        cases.len()
    );
    if mismatches != 0 {
        return Err("finite binary64 conversion mismatch".into());
    }
    // Disable round-to-nearest to prove the chosen ties detect truncation.
    let negative = run(shader.replace("if guard && (sticky", "if false && guard && (sticky"))?;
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
