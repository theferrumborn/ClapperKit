// Shared reservoirs for distant lights. Their domain is the light index, not
// a surface position. No reprojection or history of visibility is required.
use super::*;

const BANK: usize = 1024;
fn bank(lights: &[(V, V)], seed: u64) -> Vec<[f32; 2]> {
    let mut rng = Rng(seed);
    let powers: Vec<_> = lights
        .iter()
        .map(|(_, v)| v[0].max(v[1]).max(v[2]))
        .collect();
    // Keep support for lights that were black and just turned on.
    let floor = powers.iter().copied().fold(1e-8, f64::max) * 0.05;
    (0..BANK)
        .map(|_| {
            let (mut total, mut pick, mut selected) = (0., 0, 1.);
            for (i, &power) in powers.iter().enumerate() {
                let score = power.max(floor);
                total += score;
                if rng.next() * total < score {
                    pick = i;
                    selected = score;
                }
            }
            [pick as f32, (total / selected) as f32]
        })
        .collect()
}

pub(super) fn append(params: &mut Vec<[f32; 4]>, lights: &[(V, V)], seed: u64, frame: u64) {
    if lights.len() < 2 {
        return;
    }
    // Deterministic replay of the previous bank from the immutable proposal
    // distribution. Current directions and power are always re-evaluated on GPU.
    let make = |f: u64| {
        bank(
            lights,
            seed ^ 0x85ebca6b27d4eb2f ^ f.wrapping_mul(0xd1342543de82ef95),
        )
    };
    let now = make(frame);
    let old = make(frame.wrapping_sub(1));
    params.extend(
        now.into_iter()
            .zip(old)
            .map(|(a, b)| [a[0], a[1], b[0], b[1]]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn proposal_replay_and_inverse_weights() {
        let lights = [(ZERO, [1.; 3]), (ZERO, [3.; 3]), (ZERO, ZERO)];
        let (mut a, mut b) = (Vec::new(), Vec::new());
        append(&mut a, &lights, 23, 14);
        append(&mut b, &lights, 23, 15);
        let mut hits = [0; 3];
        for (x, y) in a.iter().zip(b) {
            assert_eq!(x[..2], y[2..]);
            let k = x[0] as usize;
            hits[k] += 1;
            let expected = 4.15 / [1., 3., 0.15][k];
            assert!((x[1] - expected).abs() < 1e-5);
        }
        assert!(hits.iter().all(|&n| n > 0));
    }
}
