//! Bounded shared lattice for the pinned HyperFrames quintic noise.
use std::sync::OnceLock;

// ridged-burn and swirl-vortex sample five rotated octaves starting in [0,4]^2; an
// independent spark field in [0,80]^2; both fit inside this lattice.
pub(crate) const RADIUS: i32 = 128;
pub(crate) const SIDE: usize = (2 * RADIUS + 1) as usize;
#[cfg(feature = "gpu")]
pub(crate) const TABLE_BYTES: u64 = (SIDE * SIDE * 4) as u64;
static LATTICE: OnceLock<Option<Vec<f32>>> = OnceLock::new();

pub(crate) fn lattice() -> Option<&'static [f32]> {
    LATTICE
        .get_or_init(|| {
            let mut values = Vec::new();
            values.try_reserve_exact(SIDE * SIDE).ok()?;
            for y in -RADIUS..=RADIUS {
                for x in -RADIUS..=RADIUS {
                    // Force software sin so the same lattice is used on ARM and x86.
                    // This spelling retains the pinned literal's original f32 bits.
                    let value = libm::sinf(x as f32 * 127.1 + y as f32 * 311.7) * 43_758.547;
                    values.push(value - value.floor());
                }
            }
            Some(values)
        })
        .as_deref()
}

fn hash(table: &[f32], x: i32, y: i32) -> f32 {
    debug_assert!((-RADIUS..=RADIUS).contains(&x) && (-RADIUS..=RADIUS).contains(&y));
    table[(y + RADIUS) as usize * SIDE + (x + RADIUS) as usize]
}

pub(crate) fn vnoise(table: &[f32], x: f32, y: f32) -> f32 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let quintic = |f: f32| f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let u = quintic(fx);
    let v = quintic(fy);
    let mix = |a: f32, b: f32, t: f32| a * (1.0 - t) + b * t;
    mix(
        mix(hash(table, ix, iy), hash(table, ix + 1, iy), u),
        mix(hash(table, ix, iy + 1), hash(table, ix + 1, iy + 1), u),
        v,
    )
}

pub(crate) fn fbm(table: &[f32], mut x: f32, mut y: f32) -> f32 {
    let (mut value, mut amplitude) = (0.0, 0.5);
    for _ in 0..5 {
        value += amplitude * vnoise(table, x, y);
        (x, y) = ((0.8 * x - 0.6 * y) * 2.02, (0.6 * x + 0.8 * y) * 2.02);
        amplitude *= 0.5;
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::excessive_precision)]
    fn lattice_matches_reference_and_ridged_bounds() {
        let table = lattice().unwrap();
        for (x, y, expected) in [
            (0, 0, 0.0),
            (1, 0, 0.3203125),
            (0, 1, 0.404296875),
            (-3, 7, 0.669921875),
            (80, 80, 0.8681640625),
        ] {
            assert_eq!(hash(table, x, y), expected);
        }
        // The rotation is unit length; four 2.02 scale steps keep the
        // sqrt(32) initial radius below 95, leaving room for +1 neighbors.
        assert!(32_f64.sqrt() * 2.02_f64.powi(4) + 2.0 < f64::from(RADIUS));
        for y in 0..=64 {
            for x in 0..=64 {
                let mut px = x as f32 / 16.0;
                let mut py = y as f32 / 16.0;
                for _ in 0..5 {
                    assert!((0.0..=1.0).contains(&vnoise(table, px, py)));
                    (px, py) = ((0.8 * px - 0.6 * py) * 2.02, (0.6 * px + 0.8 * py) * 2.02);
                }
                assert!((0.0..=1.0).contains(&vnoise(table, x as f32 * 1.25, y as f32 * 1.25)));
            }
        }
    }
}
