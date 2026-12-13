use rve_core::math3d::Mat4;
use rve_core::skinning::{SkinVertex, skin_normals};

fn vertex(joints: [u16; 4], weights: [f64; 4]) -> SkinVertex {
    SkinVertex {
        position: [0.0; 3],
        joints,
        weights,
    }
}

fn scale(x: f64, y: f64, z: f64) -> Mat4 {
    Mat4::from_columns([
        x, 0.0, 0.0, 0.0, 0.0, y, 0.0, 0.0, 0.0, 0.0, z, 0.0, 0.0, 0.0, 0.0, 1.0,
    ])
    .unwrap()
}

fn near(actual: [f64; 3], expected: [f64; 3]) {
    // Compare normalized vector components within a small floating-point tolerance.
    for axis in 0..3 {
        assert!(
            (actual[axis] - expected[axis]).abs() <= 1.0e-12,
            "{actual:?} != {expected:?}"
        );
    }
}

#[test]
fn identity_and_right_angle_rotation_preserve_expected_normals() {
    // Identity leaves the direction unchanged; rotation transports the normal.
    let rotation = Mat4::from_columns([
        0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ])
    .unwrap();
    let vertices = [
        vertex([0; 4], [1.0, 0.0, 0.0, 0.0]),
        vertex([1; 4], [1.0, 0.0, 0.0, 0.0]),
    ];
    let result = skin_normals(
        &[[1.0, 2.0, 2.0], [1.0, 0.0, 0.0]],
        &vertices,
        &[Mat4::IDENTITY, rotation],
        256,
    )
    .unwrap();
    near(result[0], [1.0 / 3.0, 2.0 / 3.0, 2.0 / 3.0]);
    near(result[1], [0.0, 1.0, 0.0]);
}

#[test]
fn nonuniform_scale_uses_inverse_transpose_before_normalizing() {
    // A diagonal scale (2,3,4) maps (1,1,1) to a direction proportional to (1/2,1/3,1/4).
    let input = [vertex([0; 4], [1.0, 0.0, 0.0, 0.0])];
    let expected_length = (1.0 / 4.0 + 1.0 / 9.0 + 1.0 / 16.0_f64).sqrt();
    let result = skin_normals(&[[1.0; 3]], &input, &[scale(2.0, 3.0, 4.0)], 256).unwrap();
    near(
        result[0],
        [
            0.5 / expected_length,
            (1.0 / 3.0) / expected_length,
            0.25 / expected_length,
        ],
    );
}

#[test]
fn reflection_and_two_joint_blended_scale_transform_normal_direction() {
    // Reflections retain the geometric inverse-transpose direction, then normalization is explicit.
    let reflected = [vertex([0; 4], [1.0, 0.0, 0.0, 0.0])];
    let reflected_result = skin_normals(
        &[[1.0, 1.0, 0.0]],
        &reflected,
        &[scale(-1.0, 1.0, 1.0)],
        256,
    )
    .unwrap();
    let diagonal = 2.0_f64.sqrt();
    near(reflected_result[0], [-1.0 / diagonal, 1.0 / diagonal, 0.0]);

    // Averaged scales form diag(2,1,1), whose inverse-transpose maps (1,1,0) to (1/2,1,0).
    let blended = [vertex([0, 1, 0, 0], [0.5, 0.5, 0.0, 0.0])];
    let result = skin_normals(
        &[[1.0, 1.0, 0.0]],
        &blended,
        &[scale(1.0, 1.0, 1.0), scale(3.0, 1.0, 1.0)],
        256,
    )
    .unwrap();
    let length = 1.25_f64.sqrt();
    near(result[0], [0.5 / length, 1.0 / length, 0.0]);
}

#[test]
fn blended_normal_stays_perpendicular_to_the_transformed_tangent() {
    // Inverting the blended matrix differs from blending individual inverse matrices.
    let vertex = [vertex([0, 1, 0, 0], [0.5, 0.5, 0.0, 0.0])];
    let normal = skin_normals(
        &[[1.0, 1.0, 0.0]],
        &vertex,
        &[scale(2.0, 1.0, 1.0), scale(1.0, 3.0, 1.0)],
        256,
    )
    .unwrap()[0];
    near(normal, [0.8, 0.6, 0.0]);
    assert!((normal[0] * 1.5 - normal[1] * 2.0).abs() < 1.0e-12);
}

#[test]
fn shear_and_translation_use_the_linear_inverse_transpose() {
    // x' = x + y + 8 has inverse-transpose normal (1,-1,0), regardless of translation.
    let shear = Mat4::from_columns([
        1.0, 0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 8.0, 2.0, 1.0, 1.0,
    ])
    .unwrap();
    let v = [vertex([0; 4], [1.0, 0.0, 0.0, 0.0])];
    let n = skin_normals(&[[1.0, 0.0, 0.0]], &v, &[shear], 256).unwrap()[0];
    let reciprocal = 1.0 / 2.0_f64.sqrt();
    near(n, [reciprocal, -reciprocal, 0.0]);
}

#[test]
fn near_singular_scaled_matrices_are_rejected() {
    // A nearly collapsed axis makes the inverse transpose too sensitive to rounding.
    let v = [vertex([0; 4], [1.0, 0.0, 0.0, 0.0])];
    assert!(
        skin_normals(
            &[[0.0, 1.0, 0.0]],
            &v,
            &[scale(1.0, 1.0, f64::EPSILON)],
            256
        )
        .is_err()
    );
}

#[test]
fn common_extreme_scale_preserves_the_result_and_projective_is_rejected() {
    // A common positive factor does not alter the transformed unit normal.
    let v = [vertex([0; 4], [1.0, 0.0, 0.0, 0.0])];
    let reference = [1.0 / 3.0, 2.0 / 3.0, 2.0 / 3.0];
    for s in [1.0e-250, 1.0e250] {
        near(
            skin_normals(&[[1.0, 2.0, 2.0]], &v, &[scale(s, s, s)], 256).unwrap()[0],
            reference,
        );
    }
    let mut columns = Mat4::IDENTITY.to_columns();
    columns[3] = 0.25;
    assert!(
        skin_normals(
            &[[1.0, 0.0, 0.0]],
            &v,
            &[Mat4::from_columns(columns).unwrap()],
            256
        )
        .is_err()
    );
}

#[test]
fn positive_weight_underflow_is_rejected_on_normal_path() {
    // The normal path shares the same weight admission as the position path.
    let v = [vertex(
        [0, 1, 0, 0],
        [2.0_f64.powi(-600), 2.0_f64.powi(600), 0.0, 0.0],
    )];
    assert!(
        skin_normals(
            &[[1.0, 0.0, 0.0]],
            &v,
            &[Mat4::IDENTITY, Mat4::IDENTITY],
            256
        )
        .is_err()
    );
}

#[test]
fn singular_blended_transform_and_bad_normals_are_rejected() {
    // The blended x scale vanishes and has no well-defined inverse transpose.
    let input = [vertex([0, 1, 0, 0], [0.5, 0.5, 0.0, 0.0])];
    assert!(
        skin_normals(
            &[[1.0, 0.0, 0.0]],
            &input,
            &[scale(1.0, 1.0, 1.0), scale(-1.0, 1.0, 1.0)],
            256
        )
        .is_err()
    );
    assert!(skin_normals(&[[0.0; 3]], &input, &[Mat4::IDENTITY, Mat4::IDENTITY], 256).is_err());
    assert!(
        skin_normals(
            &[[f64::NAN, 1.0, 0.0]],
            &input,
            &[Mat4::IDENTITY, Mat4::IDENTITY],
            256
        )
        .is_err()
    );
}

#[test]
fn source_indices_shapes_and_output_budget_are_checked() {
    // Zero-weight indices do not access the palette, but every active reference must be valid.
    let zero_only = [vertex([u16::MAX, 0, 0, 0], [0.0, 0.0, 0.0, 0.0])];
    assert!(skin_normals(&[[1.0, 0.0, 0.0]], &zero_only, &[Mat4::IDENTITY], 256).is_err());
    let unused = [vertex([0, u16::MAX, 0, 0], [1.0, 0.0, 0.0, 0.0])];
    assert!(skin_normals(&[[0.0, 1.0, 0.0]], &unused, &[Mat4::IDENTITY], 256).is_ok());
    let active_bad = [vertex([1, 0, 0, 0], [1.0, 0.0, 0.0, 0.0])];
    assert!(skin_normals(&[[0.0, 1.0, 0.0]], &active_bad, &[Mat4::IDENTITY], 256).is_err());
    assert!(skin_normals(&[[1.0, 0.0, 0.0]], &unused, &[Mat4::IDENTITY], 23).is_err());
    assert!(skin_normals(&[], &[], &[], 0).unwrap().is_empty());
    assert!(skin_normals(&[[1.0, 0.0, 0.0]], &[], &[], 256).is_err());
}
