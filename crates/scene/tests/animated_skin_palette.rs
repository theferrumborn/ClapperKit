//! Scene-clock joint sampling uses the same validated 3D transform channels as native objects.

use rve_animation::{Easing, Keyframe};
use rve_core::{
    FrameSample,
    math3d::{Mat4, Vec3},
};
use rve_scene::{
    scene3d::{
        Axis3d, AxisTrack3d, QuaternionKeyframe3d, SourceLimits3d, Transform3d,
        TransformAnimation3d,
    },
    scene3d_eval::{AnimatedSkinJoint3d, sample_skin_palette3d},
};

fn identity_transform() -> Transform3d {
    Transform3d {
        translation: [0.0; 3],
        rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
    }
}

fn empty_animation() -> TransformAnimation3d {
    TransformAnimation3d {
        translation: vec![],
        scale: vec![],
        rotation: vec![],
    }
}

fn joint(parent: Option<usize>) -> AnimatedSkinJoint3d {
    AnimatedSkinJoint3d {
        parent,
        transform: identity_transform(),
        animations: empty_animation(),
        inverse_bind: Mat4::IDENTITY.to_columns(),
    }
}

fn point(matrix: Mat4) -> [f64; 3] {
    Vec3::new([0.0; 3])
        .and_then(|v| matrix.transform_point(v))
        .unwrap()
        .to_array()
}

fn sample(
    joints: &[AnimatedSkinJoint3d],
    at: FrameSample,
    duration: u64,
    budget: usize,
) -> Result<Vec<Mat4>, rve_scene::scene3d_eval::EvaluationError3d> {
    sample_skin_palette3d(
        joints,
        at,
        duration,
        &SourceLimits3d::default(),
        budget,
        "skin",
    )
}

#[test]
fn parent_order_animation_and_inverse_bind_share_fractional_scene_clock() {
    // Child is declared first to verify stable palette slots with parents declared later.
    let mut child = joint(Some(1));
    child.animations.translation.push(AxisTrack3d {
        axis: Axis3d::X,
        keyframes: vec![
            Keyframe {
                frame: 0,
                value: 0.0,
                easing: Easing::Linear,
            },
            Keyframe {
                frame: 2,
                value: 2.0,
                easing: Easing::Linear,
            },
        ],
    });
    child.inverse_bind[12] = -1.0;
    let mut parent = joint(None);
    parent.transform.translation[0] = 1.0;
    let palette = sample(
        &[child, parent],
        FrameSample::new(1, 1, 2).unwrap(),
        4,
        4096,
    )
    .unwrap();

    assert_eq!(palette.len(), 2);
    assert_eq!(point(palette[0]), [1.5, 0.0, 0.0]);
    assert_eq!(point(palette[1]), [1.0, 0.0, 0.0]);
}

#[test]
fn step_and_rotation_animation_are_sampled_at_fractional_boundaries() {
    let mut value = joint(None);
    value.animations.translation.push(AxisTrack3d {
        axis: Axis3d::X,
        keyframes: vec![
            Keyframe {
                frame: 0,
                value: 1.0,
                easing: Easing::Step,
            },
            Keyframe {
                frame: 2,
                value: 7.0,
                easing: Easing::Linear,
            },
        ],
    });
    value.animations.rotation = vec![
        QuaternionKeyframe3d {
            frame: 0,
            value_xyzw: [0.0, 0.0, 0.0, 1.0],
            easing: Easing::Linear,
        },
        QuaternionKeyframe3d {
            frame: 2,
            value_xyzw: [0.0, 0.0, 1.0, 0.0],
            easing: Easing::Linear,
        },
    ];
    let before = sample(
        &[value.clone()],
        FrameSample::new(1, 1, 2).unwrap(),
        4,
        4096,
    )
    .unwrap();
    let after = sample(&[value], FrameSample::integer(2), 4, 4096).unwrap();
    assert!((point(before[0])[0] - 1.0).abs() < 1e-12);
    let rotated = before[0]
        .transform_point(Vec3::new([1.0, 0.0, 0.0]).unwrap())
        .unwrap()
        .to_array();
    assert!(
        (rotated[0] - (1.0 - 0.7071067811865475)).abs() < 1e-12
            && (rotated[1] - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-12
    );
    let rotated_at_key = after[0]
        .transform_point(Vec3::new([1.0, 0.0, 0.0]).unwrap())
        .unwrap()
        .to_array();
    assert!((rotated_at_key[0] - 6.0).abs() < 1e-12 && rotated_at_key[1].abs() < 1e-12);
}

#[test]
fn invalid_hierarchies_sources_interpolated_scale_and_budgets_are_rejected() {
    assert!(
        sample(
            &[joint(Some(1)), joint(Some(0))],
            FrameSample::integer(0),
            2,
            4096
        )
        .is_err()
    );
    assert!(sample(&[joint(Some(7))], FrameSample::integer(0), 2, 4096).is_err());
    assert!(sample(&[joint(None)], FrameSample::integer(0), 2, 1).is_err());
    // Remapped clocks beyond the owner duration hold the last authored pose.
    assert!(sample(&[joint(None)], FrameSample::integer(2), 2, 4096).is_ok());
    assert!(sample(&[], FrameSample::integer(0), 2, 4096).is_err());

    let mut invalid_inverse = joint(None);
    invalid_inverse.inverse_bind[3] = 0.5;
    assert!(sample(&[invalid_inverse], FrameSample::integer(0), 2, 4096).is_err());

    let mut duplicate_axis = joint(None);
    duplicate_axis.animations.translation = vec![
        AxisTrack3d {
            axis: Axis3d::X,
            keyframes: vec![Keyframe {
                frame: 0,
                value: 0.0,
                easing: Easing::Linear,
            }],
        },
        AxisTrack3d {
            axis: Axis3d::X,
            keyframes: vec![Keyframe {
                frame: 0,
                value: 1.0,
                easing: Easing::Linear,
            }],
        },
    ];
    assert!(sample(&[duplicate_axis], FrameSample::integer(0), 2, 4096).is_err());

    // Nonzero source scales may interpolate to zero; runtime sampling must reject the singular pose.
    let mut collapsing = joint(None);
    collapsing.animations.scale.push(AxisTrack3d {
        axis: Axis3d::X,
        keyframes: vec![
            Keyframe {
                frame: 0,
                value: 1.0,
                easing: Easing::Linear,
            },
            Keyframe {
                frame: 2,
                value: -1.0,
                easing: Easing::Linear,
            },
        ],
    });
    assert!(sample(&[collapsing], FrameSample::integer(1), 3, 4096).is_err());
}

#[test]
fn aggregate_key_limit_and_palette_overlap_budget_are_enforced() {
    let one = joint(None);
    // This covers the sampled joint itself but leaves no room for palette and scratch.
    let sampled_bytes = std::mem::size_of::<rve_core::skinning::SkinJoint>();
    assert!(sample(&[one], FrameSample::integer(0), 3, sampled_bytes).is_err());

    let mut a = joint(None);
    a.animations.translation.push(AxisTrack3d {
        axis: Axis3d::X,
        keyframes: vec![
            Keyframe {
                frame: 0,
                value: 0.0,
                easing: Easing::Linear,
            },
            Keyframe {
                frame: 1,
                value: 1.0,
                easing: Easing::Linear,
            },
        ],
    });
    let limits = SourceLimits3d {
        max_animation_keys: 3,
        ..Default::default()
    };
    // Each joint fits alone; the joint table must charge the combined key count.
    assert!(
        sample_skin_palette3d(
            &[a.clone()],
            FrameSample::integer(0),
            3,
            &limits,
            4096,
            "skin"
        )
        .is_ok()
    );
    assert!(
        sample_skin_palette3d(
            &[a.clone(), a],
            FrameSample::integer(0),
            3,
            &limits,
            4096,
            "skin"
        )
        .is_err()
    );
}
