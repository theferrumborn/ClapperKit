//! Shared linear frame admission on CPU and after GPU readback.
use fearless_simd::{Level, dispatch, f32x8, prelude::*};
use std::sync::LazyLock;

// Detect NEON, AVX2 or SSE4.2 once per process without changing target-cpu.
static LEVEL: LazyLock<Level> = LazyLock::new(Level::new);

pub(super) fn valid(pixels: &[[f32; 4]], opaque: bool) -> bool {
    if pixels.len() < 8 || LEVEL.is_fallback() {
        return scalar(pixels, opaque);
    }
    dispatch!(*LEVEL, simd => pairs(simd,pixels,opaque))
}

fn scalar(pixels: &[[f32; 4]], opaque: bool) -> bool {
    pixels.iter().all(|p| {
        p.iter().all(|x| x.is_finite())
            && if opaque {
                p[3] == 1.
            } else {
                (0.0..=1.).contains(&p[3])
            }
    })
}

#[inline(always)]
fn pairs<S: Simd>(simd: S, pixels: &[[f32; 4]], opaque: bool) -> bool {
    // Ordered comparisons reject either sign of infinity and every NaN.
    // Preserve negative finite radiance and the full HDR range.
    let lo = f32x8::from_fn(simd, |i| {
        if i % 4 == 3 {
            if opaque { 1. } else { 0. }
        } else {
            f32::MIN
        }
    });
    let hi = f32x8::from_fn(simd, |i| if i % 4 == 3 { 1. } else { f32::MAX });
    let (blocks, tail) = pixels.as_chunks::<2>();
    for block in blocks {
        let v = f32x8::from_slice(simd, block.as_flattened());
        if !(v.simd_ge(lo) & v.simd_le(hi)).all_true() {
            return false;
        }
    }
    scalar(tail, opaque)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compare_each_channel_and_tail_to_reference() {
        eprintln!("radiance dispatch {:?}", *LEVEL);
        for n in [0, 1, 7, 8, 9, 16, 17] {
            let mut pixels = vec![[f32::MIN, f32::MAX, -0., 1.]; n];
            for opaque in [false, true] {
                assert!(valid(&pixels, opaque));
                for i in 0..n * 4 {
                    let old = pixels[i / 4][i % 4];
                    for x in [
                        f32::NAN,
                        f32::NEG_INFINITY,
                        f32::INFINITY,
                        -0.1,
                        -0.,
                        0.5,
                        1.,
                        1.01,
                        f32::from_bits(1),
                        f32::from_bits(0xffc00001),
                    ] {
                        pixels[i / 4][i % 4] = x;
                        assert_eq!(
                            valid(&pixels, opaque),
                            scalar(&pixels, opaque),
                            "n={n} lane={i} x={x}"
                        );
                    }
                    pixels[i / 4][i % 4] = old;
                }
            }
        }
    }

    // Opt in to in-memory timings. Never create an image or encoded output.
    #[test]
    #[ignore = "release throughput diagnostic"]
    fn benchmark_linear_validation() {
        use std::{hint::black_box, time::Instant};
        let pixels = vec![[0.1, 0.2, 1.4, 1.]; 1920 * 1080];
        for validate in [scalar, valid] {
            let mut samples = Vec::new();
            for _ in 0..21 {
                let start = Instant::now();
                assert!(validate(black_box(&pixels), true));
                samples.push(start.elapsed());
            }
            samples.sort();
            eprintln!("{:?} 1080p median {:?}", *LEVEL, samples[10]);
        }
    }
}
