//! Mathematical tests for the experimental perspective footprint planes.
use super::*;

fn close(a: f64, b: f64, eps: f64) {
    assert!((a - b).abs() <= eps, "{a} != {b}");
}

#[test]
fn affine_gradients_mirror_and_unclamped_uv() {
    let clip = [[-1., 1., 0., 1.], [1., 1., 0., 1.], [-1., -1., 0., 1.]];
    let uv = [[0., 0.], [2., 0.], [0., 3.]];
    let f = TextureFootprint3d::new(clip, uv, [100, 100]).unwrap();
    let p = f.sample([25., 50.]).unwrap();
    close(p.uv[0], 0.5, 1e-12);
    close(p.uv[1], 1.5, 1e-12);
    close(p.dx[0], 0.02, 1e-12);
    close(p.dx[1], 0., 1e-12);
    close(p.dy[0], 0., 1e-12);
    close(p.dy[1], 0.03, 1e-12);
    // Mirroring the triangle order must not alter its plane.
    let reverse = TextureFootprint3d::new(
        [clip[0], clip[2], clip[1]],
        [uv[0], uv[2], uv[1]],
        [100, 100],
    )
    .unwrap();
    let q = reverse.sample([25., 50.]).unwrap();
    for i in 0..2 {
        close(p.uv[i], q.uv[i], 1e-12);
        close(p.dx[i], q.dx[i], 1e-12);
        close(p.dy[i], q.dy[i], 1e-12);
    }
}

#[test]
fn perspective_derivatives_and_fan_points_match_independent_reference() {
    // Screen corners are (0,0), (100,0), (0,100); w varies per source vertex.
    let clip = [[-1., 1., 0., 1.], [2., 2., 0., 2.], [-4., -4., 0., 4.]];
    let uv = [[0., 0.], [1., 0.], [0., 1.]];
    let f = TextureFootprint3d::new(clip, uv, [100, 100]).unwrap();
    for point in [[10., 10.], [45., 15.], [15., 45.]] {
        let p = f.sample(point).unwrap();
        // Barycentric reciprocal-w interpolation independently checks points
        // that may belong to different fan triangles after clipping.
        let l = [
            1.0 - point[0] / 100.0 - point[1] / 100.0,
            point[0] / 100.0,
            point[1] / 100.0,
        ];
        let q = l[0] + l[1] / 2.0 + l[2] / 4.0;
        close(p.uv[0], l[1] / 2.0 / q, 1e-12);
        close(p.uv[1], l[2] / 4.0 / q, 1e-12);
        let h = 1e-3;
        let xp = f.sample([point[0] + h, point[1]]).unwrap();
        let xm = f.sample([point[0] - h, point[1]]).unwrap();
        let yp = f.sample([point[0], point[1] + h]).unwrap();
        let ym = f.sample([point[0], point[1] - h]).unwrap();
        for i in 0..2 {
            close(p.dx[i], (xp.uv[i] - xm.uv[i]) / (2.0 * h), 1e-9);
            close(p.dy[i], (yp.uv[i] - ym.uv[i]) / (2.0 * h), 1e-9);
        }
    }
}

#[test]
fn one_source_plane_matches_actual_clipped_fan_vertices() {
    use crate::scene3d::clip::{ClipVertex, clip_triangle};

    // A source vertex outside the left plane creates a clipped polygon fan.
    let clip = [[-3., 0., 0.5, 1.], [0., -0.5, 1., 2.], [0., 0.5, 1., 2.]];
    let uv = [[0., 0.], [1., 0.], [1., 1.]];
    let footprint = TextureFootprint3d::new(clip, uv, [160, 90]).unwrap();
    let polygon = clip_triangle(std::array::from_fn(|i| ClipVertex {
        clip: clip[i],
        attributes: uv[i],
    }))
    .unwrap();
    assert!(polygon.triangle_count() >= 2);
    for triangle in polygon.triangles() {
        for vertex in triangle {
            let ndc = vertex.checked_ndc().unwrap();
            let point = [(ndc[0] + 1.) * 80., (1. - ndc[1]) * 45.];
            let sample = footprint.sample(point).unwrap();
            for i in 0..2 {
                close(sample.uv[i], vertex.attributes[i], 1e-12);
            }
        }
    }
}

#[test]
fn source_zero_and_negative_w_can_be_solved_without_division() {
    let uv = [[1., 0.], [0., 0.], [0., 1.]];
    for w in [0., -1.] {
        let clip = [[1., 0., 0., w], [0., 0., 0., 1.], [0., 1., 0., 1.]];
        let f = TextureFootprint3d::new(clip, uv, [100, 100]).unwrap();
        let sample = f.sample([50., 50.]).unwrap();
        close(sample.uv[0], 0., 1e-12);
        close(sample.uv[1], 0., 1e-12);
    }
}

#[test]
fn invalid_dimensions_inputs_and_degenerate_system_fail_explicitly() {
    let clip = [[-1., 1., 0., 1.], [1., 1., 0., 1.], [-1., -1., 0., 1.]];
    let uv = [[0., 0.], [1., 0.], [0., 1.]];
    assert!(matches!(
        TextureFootprint3d::new(clip, uv, [0, 1]),
        Err(FootprintError3d::Dimensions)
    ));
    let mut bad = uv;
    bad[0][0] = f64::NAN;
    assert!(matches!(
        TextureFootprint3d::new(clip, bad, [1, 1]),
        Err(FootprintError3d::NonFinite)
    ));
    assert!(matches!(
        TextureFootprint3d::new([clip[0]; 3], uv, [1, 1]),
        Err(FootprintError3d::IllConditioned)
    ));
    let f = TextureFootprint3d::new(clip, uv, [1, 1]).unwrap();
    assert!(matches!(
        f.sample([f64::INFINITY, 0.]),
        Err(FootprintError3d::NonFinite)
    ));
}

#[test]
fn nonzero_terms_cannot_disappear_during_normalization() {
    // Extreme but finite inputs must reject rather than silently turn UV into zero.
    let s = 1e300;
    let clip = [[-s, s, 0.0, s], [s, s, 0.0, s], [-s, -s, 0.0, s]];
    let uv = [[1e-300, 1e-300]; 3];
    assert!(matches!(
        TextureFootprint3d::new(clip, uv, [64, 64]),
        Err(FootprintError3d::Arithmetic)
    ));
}

#[cfg(feature = "gpu")]
#[test]
fn gpu_coefficient_packing_rejects_overflow_and_subnormal_values() {
    let mut plane = TextureFootprint3d {
        planes: [[0.0; 3]; 3],
    };
    plane.planes[0][0] = f64::from(f32::MAX) * 2.0;
    assert_eq!(
        plane.gpu_coefficients().unwrap_err(),
        FootprintError3d::Arithmetic
    );
    plane.planes[0][0] = f64::from(f32::MIN_POSITIVE) / 2.0;
    assert_eq!(
        plane.gpu_coefficients().unwrap_err(),
        FootprintError3d::Arithmetic
    );
    plane.planes[0][0] = f64::from(f32::MIN_POSITIVE);
    assert_eq!(plane.gpu_coefficients().unwrap()[0][0], f32::MIN_POSITIVE);
}

#[test]
fn explicit_lod_tracks_texel_footprint_and_saturates_extremes() {
    // Two texels per pixel select LOD 1; UV itself stays independent of clamp.
    let mut sample = TextureFootprintSample3d {
        uv: [2.0, -3.0],
        dx: [2.0 / 64.0, 0.0],
        dy: [0.0, 0.5 / 32.0],
    };
    close(sample.lod([64, 32], 7).unwrap(), 1.0, 1e-12);
    sample.dx[0] = f64::MAX;
    close(sample.lod([64, 32], 7).unwrap(), 6.0, 0.0);
    // A constant-width texture must not blur vertically because U changes.
    close(sample.lod([1, 32], 6).unwrap(), 0.0, 0.0);
    assert!(matches!(
        sample.lod([1, 1], 2),
        Err(FootprintError3d::Dimensions)
    ));
    assert!(matches!(
        sample.lod([0, 32], 7),
        Err(FootprintError3d::Dimensions)
    ));
    sample.dx[0] = f64::NAN;
    assert!(matches!(
        sample.lod([64, 32], 7),
        Err(FootprintError3d::NonFinite)
    ));
}
