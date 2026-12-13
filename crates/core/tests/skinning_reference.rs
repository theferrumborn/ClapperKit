use rve_core::math3d::Mat4;
use rve_core::skinning::{SkinVertex, skin_positions};
use std::mem::size_of;

fn vertex(position: [f64; 3], joints: [u16; 4], weights: [f64; 4]) -> SkinVertex {
    SkinVertex {
        position,
        joints,
        weights,
    }
}

fn translated(x: f64, y: f64, z: f64) -> Mat4 {
    let mut columns = Mat4::IDENTITY.to_columns();
    columns[12] = x;
    columns[13] = y;
    columns[14] = z;
    Mat4::from_columns(columns).unwrap()
}

#[test]
fn identity_palette_preserves_vertex_positions_and_order() {
    // The reference path leaves positions untouched under identity transforms.
    let input = [
        vertex([1.0, -2.0, 3.5], [0; 4], [1.0, 0.0, 0.0, 0.0]),
        vertex([-4.0, 5.25, 0.0], [0; 4], [0.0, 2.0, 0.0, 0.0]),
    ];
    let result = skin_positions(&input, &[Mat4::IDENTITY], 2 * size_of::<[f64; 3]>()).unwrap();
    assert_eq!(result, [[1.0, -2.0, 3.5], [-4.0, 5.25, 0.0]]);
}

#[test]
fn one_joint_translation_is_applied_to_the_position() {
    // Translation is applied once regardless of the positive input weight scale.
    let input = [vertex([1.0, 2.0, 3.0], [0; 4], [7.0, 0.0, 0.0, 0.0])];
    let result =
        skin_positions(&input, &[translated(-2.0, 0.5, 4.0)], size_of::<[f64; 3]>()).unwrap();
    assert_eq!(result, [[-1.0, 2.5, 7.0]]);
}

#[test]
fn two_joint_weights_blend_transformed_positions() {
    // The analytical x result is 0.25*0 + 0.75*4 for the same source point.
    let input = [vertex(
        [0.0, 0.0, 0.0],
        [0, 1, 0, 0],
        [0.25, 0.75, 0.0, 0.0],
    )];
    let result = skin_positions(&input, &[Mat4::IDENTITY, translated(4.0, 0.0, 0.0)], 24).unwrap();
    assert_eq!(result, [[3.0, 0.0, 0.0]]);
}

#[test]
fn quarter_turn_and_extreme_weights_have_an_analytic_result() {
    // The midpoint stays finite even when a naive sum of the two weights would overflow.
    let quarter = Mat4::from_columns([
        0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ])
    .unwrap();
    let input = [vertex(
        [1.0, 0.0, 0.0],
        [0, 1, 0, 0],
        [f64::MAX, f64::MAX, 0.0, 0.0],
    )];
    let result = skin_positions(&input, &[Mat4::IDENTITY, quarter], 24).unwrap();
    assert_eq!(result, [[0.5, 0.5, 0.0]]);
}

#[test]
fn tiny_positive_weight_with_large_transform_is_not_silently_discarded() {
    // Its mathematical contribution is 2^-200 even though the ratio underflows f64.
    let input = [vertex(
        [0.0; 3],
        [0, 1, 0, 0],
        [2.0_f64.powi(-600), 2.0_f64.powi(600), 0.0, 0.0],
    )];
    let palette = [translated(2.0_f64.powi(1000), 0.0, 0.0), Mat4::IDENTITY];
    assert!(skin_positions(&input, &palette, 24).is_err());
}

#[test]
fn positive_weight_rescaling_does_not_change_the_result() {
    // Normalize equivalent weights before blending so source scale is immaterial.
    let palette = [Mat4::IDENTITY, translated(8.0, -4.0, 2.0)];
    let a = [vertex([2.0, 1.0, -1.0], [0, 1, 0, 0], [0.2, 0.8, 0.0, 0.0])];
    let b = [vertex([2.0, 1.0, -1.0], [0, 1, 0, 0], [2.0, 8.0, 0.0, 0.0])];
    assert_eq!(
        skin_positions(&a, &palette, 24).unwrap(),
        skin_positions(&b, &palette, 24).unwrap()
    );
}

#[test]
fn zero_weight_joint_indices_are_not_read() {
    // Unused palette indices must not fail admission or affect the result.
    let input = [vertex(
        [3.0, 2.0, 1.0],
        [0, u16::MAX, u16::MAX, 42],
        [1.0, 0.0, 0.0, 0.0],
    )];
    let result = skin_positions(&input, &[Mat4::IDENTITY], 24).unwrap();
    assert_eq!(result, [[3.0, 2.0, 1.0]]);
}

#[test]
fn invalid_weights_and_active_joint_indices_are_rejected() {
    // Invalid source weights and enabled palette references are reported as errors.
    let all_zero = [vertex([0.0; 3], [0; 4], [0.0; 4])];
    let negative = [vertex([0.0; 3], [0; 4], [1.0, -1.0, 0.0, 0.0])];
    let non_finite = [vertex([0.0; 3], [0; 4], [f64::INFINITY, 0.0, 0.0, 0.0])];
    let invalid_joint = [vertex([0.0; 3], [1, 0, 0, 0], [1.0, 0.0, 0.0, 0.0])];
    for input in [
        &all_zero[..],
        &negative[..],
        &non_finite[..],
        &invalid_joint[..],
    ] {
        assert!(skin_positions(input, &[Mat4::IDENTITY], 24).is_err());
    }
}

#[test]
fn non_affine_palette_matrices_are_rejected() {
    // Perspective projection is invalid as a joint deformation transform.
    let mut columns = Mat4::IDENTITY.to_columns();
    columns[3] = 0.25;
    let perspective = Mat4::from_columns(columns).unwrap();
    let input = [vertex([1.0, 2.0, 3.0], [0; 4], [1.0, 0.0, 0.0, 0.0])];
    assert!(skin_positions(&input, &[perspective], 24).is_err());
}

#[test]
fn affine_scale_and_nonfinite_positions_are_handled() {
    // A column-major scale preserves position semantics without treating it as a normal.
    let scale = Mat4::from_columns([
        2.0, 0.0, 0.0, 0.0, 0.0, 3.0, 0.0, 0.0, 0.0, 0.0, 4.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ])
    .unwrap();
    let input = [vertex([1.0, -2.0, 0.5], [0; 4], [1.0, 0.0, 0.0, 0.0])];
    assert_eq!(
        skin_positions(&input, &[scale], 24).unwrap(),
        [[2.0, -6.0, 2.0]]
    );
    let bad = [vertex([f64::NAN, 0.0, 0.0], [0; 4], [1.0, 0.0, 0.0, 0.0])];
    assert!(skin_positions(&bad, &[scale], 24).is_err());
}

#[test]
fn excessive_vertex_and_palette_counts_fail_before_output_allocation() {
    // Source limits hold even when the output budget would otherwise be ample.
    let item = vertex([0.0; 3], [0; 4], [1.0, 0.0, 0.0, 0.0]);
    assert!(skin_positions(&vec![item; 131_073], &[Mat4::IDENTITY], usize::MAX).is_err());
    assert!(skin_positions(&[item], &vec![Mat4::IDENTITY; 1_025], usize::MAX).is_err());
}

#[test]
fn output_memory_budget_rejects_an_undersized_allocation() {
    // Vec may reserve extra capacity, so allow headroom for the successful case.
    let input = [
        vertex([0.0; 3], [0; 4], [1.0, 0.0, 0.0, 0.0]),
        vertex([1.0; 3], [0; 4], [1.0, 0.0, 0.0, 0.0]),
    ];
    let exact = input.len() * size_of::<[f64; 3]>();
    assert!(skin_positions(&input, &[Mat4::IDENTITY], exact - 1).is_err());
    assert_eq!(
        skin_positions(&input, &[Mat4::IDENTITY], exact * 2)
            .unwrap()
            .len(),
        2
    );
}
