use rve_core::math3d::Mat4;
use rve_core::skinning::{SkinJoint, SkinVertex, build_palette, skin_positions};
use std::mem::size_of;

fn translated(x: f64, y: f64, z: f64) -> Mat4 {
    let mut columns = Mat4::IDENTITY.to_columns();
    columns[12] = x;
    columns[13] = y;
    columns[14] = z;
    Mat4::from_columns(columns).unwrap()
}

fn rotation_z_quarter() -> Mat4 {
    // This exact right-angle rotation makes parent/local order easy to inspect.
    Mat4::from_columns([
        0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ])
    .unwrap()
}

fn joint(parent: Option<usize>, local: Mat4, inverse_bind: Mat4) -> SkinJoint {
    SkinJoint {
        parent,
        local,
        inverse_bind,
    }
}

fn point(matrix: Mat4, position: [f64; 3]) -> [f64; 3] {
    matrix
        .transform_point(rve_core::math3d::Vec3::new(position).unwrap())
        .unwrap()
        .to_array()
}

#[test]
fn arbitrary_joint_order_builds_parent_times_local_then_inverse_bind() {
    // Child zero deliberately points forward to joint two and through root one.
    let joints = [
        joint(Some(2), translated(1.0, 0.0, 0.0), Mat4::IDENTITY),
        joint(None, rotation_z_quarter(), Mat4::IDENTITY),
        joint(Some(1), translated(2.0, 0.0, 0.0), Mat4::IDENTITY),
    ];
    let palette = build_palette(&joints, 4096).unwrap();
    assert_eq!(palette.len(), 3);
    assert_eq!(point(palette[0], [0.0; 3]), [0.0, 3.0, 0.0]);
    assert_eq!(point(palette[1], [0.0; 3]), [0.0; 3]);
    assert_eq!(point(palette[2], [0.0; 3]), [0.0, 2.0, 0.0]);
}

#[test]
fn multiple_roots_remain_independent_and_original_order_is_kept() {
    // Two roots and an earlier-index child must produce entries by input index.
    let joints = [
        joint(Some(2), translated(0.0, 0.0, 4.0), Mat4::IDENTITY),
        joint(None, translated(-3.0, 1.0, 0.0), Mat4::IDENTITY),
        joint(None, translated(5.0, 0.0, 0.0), Mat4::IDENTITY),
    ];
    let palette = build_palette(&joints, 4096).unwrap();
    assert_eq!(point(palette[0], [0.0; 3]), [5.0, 0.0, 4.0]);
    assert_eq!(point(palette[1], [0.0; 3]), [-3.0, 1.0, 0.0]);
    assert_eq!(point(palette[2], [0.0; 3]), [5.0, 0.0, 0.0]);
}

#[test]
fn identity_bind_pose_cancels_joint_world_transform() {
    // An inverse bind is multiplied after the joint's accumulated world transform.
    let joints = [joint(
        None,
        translated(7.0, -2.0, 3.0),
        translated(-7.0, 2.0, -3.0),
    )];
    let palette = build_palette(&joints, 4096).unwrap();
    assert_eq!(point(palette[0], [2.0, 4.0, -1.0]), [2.0, 4.0, -1.0]);
}

#[test]
fn empty_skeleton_needs_no_allocation_budget() {
    assert!(build_palette(&[], 0).unwrap().is_empty());
}

#[test]
fn cycles_self_parent_and_out_of_range_parent_are_rejected() {
    // Parent links must form a forest even when indices are otherwise valid.
    let self_parent = [joint(Some(0), Mat4::IDENTITY, Mat4::IDENTITY)];
    let cycle = [
        joint(Some(1), Mat4::IDENTITY, Mat4::IDENTITY),
        joint(Some(0), Mat4::IDENTITY, Mat4::IDENTITY),
    ];
    let out_of_range = [joint(Some(1), Mat4::IDENTITY, Mat4::IDENTITY)];
    for joints in [&self_parent[..], &cycle[..], &out_of_range[..]] {
        assert!(build_palette(joints, 4096).is_err());
    }
}

#[test]
fn non_affine_local_and_inverse_bind_matrices_are_rejected() {
    // A projective transform is never a valid joint-space affine matrix.
    let mut columns = Mat4::IDENTITY.to_columns();
    columns[3] = 0.125;
    let non_affine = Mat4::from_columns(columns).unwrap();
    assert!(build_palette(&[joint(None, non_affine, Mat4::IDENTITY)], 4096).is_err());
    assert!(build_palette(&[joint(None, Mat4::IDENTITY, non_affine)], 4096).is_err());
}

#[test]
fn joint_limit_and_actual_owned_output_budget_are_enforced() {
    // Keep the input allocation separate from the bounded palette output.
    let one = [joint(None, Mat4::IDENTITY, Mat4::IDENTITY)];
    assert!(build_palette(&one, 0).is_err());
    assert_eq!(build_palette(&one, 4096).unwrap().len(), 1);
    let too_many = vec![joint(None, Mat4::IDENTITY, Mat4::IDENTITY); 1_025];
    assert!(build_palette(&too_many, usize::MAX).is_err());
}

#[test]
fn built_palette_can_drive_the_existing_weighted_position_reference() {
    // Bind correction preserves the root vertex while the child contributes a known offset.
    let joints = [
        joint(None, Mat4::IDENTITY, Mat4::IDENTITY),
        joint(None, translated(4.0, 0.0, 0.0), Mat4::IDENTITY),
    ];
    let palette = build_palette(&joints, 4096).unwrap();
    let vertex = [SkinVertex {
        position: [0.0, 2.0, 0.0],
        joints: [0, 1, 0, 0],
        weights: [0.25, 0.75, 0.0, 0.0],
    }];
    let result = skin_positions(&vertex, &palette, size_of::<[f64; 3]>()).unwrap();
    assert_eq!(result, [[3.0, 2.0, 0.0]]);
}

#[test]
fn reverse_order_maximum_depth_and_scaled_parent_are_composed() {
    // A reversed hierarchy reaches the cap without recursive stack growth.
    let mut joints = vec![joint(None, translated(1.0, 0.0, 0.0), Mat4::IDENTITY); 1024];
    for (index, joint) in joints.iter_mut().enumerate().take(1023) {
        joint.parent = Some(index + 1);
    }
    let palette = build_palette(&joints, 1024 * 256).unwrap();
    assert_eq!(point(palette[0], [0.0; 3]), [1024.0, 0.0, 0.0]);
    let scale = Mat4::from_columns([
        2.0, 0.0, 0.0, 0.0, 0.0, 3.0, 0.0, 0.0, 0.0, 0.0, 4.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ])
    .unwrap();
    let joints = [
        joint(None, scale, Mat4::IDENTITY),
        joint(Some(0), translated(1.0, 2.0, 3.0), Mat4::IDENTITY),
    ];
    assert_eq!(
        point(build_palette(&joints, 4096).unwrap()[1], [0.0; 3]),
        [2.0, 6.0, 12.0]
    );
}

#[test]
fn matrix_composition_overflow_is_rejected() {
    // Overflowing finite translations cannot silently enter the palette.
    let huge = translated(f64::MAX, 0.0, 0.0);
    let joints = [
        joint(None, huge, Mat4::IDENTITY),
        joint(Some(0), huge, Mat4::IDENTITY),
    ];
    assert!(build_palette(&joints, 4096).is_err());
}
