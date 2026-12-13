//! CLI integration checks for the shared native model camera.
pub(super) use rve_import3d::fit::{aim, perspective};

#[cfg(test)]
mod tests {
    use super::perspective;
    use rve_import3d::Bounds3;

    // The independent projection below checks every bound corner against the fitted frustum.
    fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
        a.into_iter().zip(b).map(|(left, right)| left * right).sum()
    }
    #[test]
    fn corners_fit_landscape_portrait_flat_tiny_and_large_bounds() {
        let z = [0.4531538935, 0.4226182617, 0.7848855672];
        for (width, height) in [(1920, 1080), (1080, 1920), (1, 4096)] {
            for bounds in [
                Bounds3 {
                    min: [-1., -1., -1.],
                    max: [1., 1., 1.],
                },
                Bounds3 {
                    min: [-100., -1., 0.],
                    max: [100., 1., 0.],
                },
                Bounds3 {
                    min: [0., 0., 0.],
                    max: [0., 0., 0.],
                },
                Bounds3 {
                    min: [-100000., -0.001, -50.],
                    max: [100000., 0.001, 50.],
                },
            ] {
                let fit = perspective(bounds, width, height, 40., z).unwrap();
                let c =
                    [0, 1, 2].map(|i| (f64::from(bounds.min[i]) + f64::from(bounds.max[i])) / 2.);
                let mag = dot(z, z).sqrt();
                let z = z.map(|v| v / mag);
                let horizontal = z[0].hypot(z[2]);
                let right = [z[2] / horizontal, 0., -z[0] / horizontal];
                let up = [
                    -z[1] * z[0] / horizontal,
                    horizontal,
                    -z[1] * z[2] / horizontal,
                ];
                let tan_v = 20_f64.to_radians().tan();
                let tan_h = tan_v * f64::from(width) / f64::from(height);
                for mask in 0..8_u8 {
                    let p = [0, 1, 2].map(|i| {
                        f64::from(if mask & (1 << i) == 0 {
                            bounds.min[i]
                        } else {
                            bounds.max[i]
                        })
                    });
                    let rel = [0, 1, 2].map(|i| p[i] - fit.eye[i]);
                    let depth = -dot(rel, z);
                    assert!(
                        depth >= fit.near && depth <= fit.far,
                        "{width}x{height}, {c:?}"
                    );
                    assert!(dot(rel, right).abs() <= depth * tan_h * 0.9000001);
                    assert!(dot(rel, up).abs() <= depth * tan_v * 0.9000001);
                }
            }
        }
    }
    #[test]
    fn invalid_viewports_and_bounds_fail() {
        let direction = [1., 1., 1.];
        let good = Bounds3 {
            min: [0., 0., 0.],
            max: [1., 1., 1.],
        };
        assert!(perspective(good, 0, 100, 40., direction).is_err());
        assert!(perspective(good, 100, 100, 0., direction).is_err());
        assert!(
            perspective(
                Bounds3 {
                    min: [2., 0., 0.],
                    max: [1., 1., 1.]
                },
                100,
                100,
                40.,
                direction
            )
            .is_err()
        );
        assert!(perspective(good, 100, 100, 40., [0., 1., 0.]).is_err());
    }
}
