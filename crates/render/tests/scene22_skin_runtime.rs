//! Animated skinning must reach the canonical camera and shadow preparation paths.
use rve_animation::{Easing, Keyframe};
use rve_core::{FrameSample, math3d::Mat4};
use rve_render::scene3d::prepare::{PreparationBudget3d, PreparedScene3d};
use rve_scene::{
    scene3d::{
        AlphaMode3d, Axis3d, AxisTrack3d, Camera3d, CullMode3d, DirectionalLight3d, Material3d,
        Mesh3d, MeshSource3d, Object3d, Pose3d, PoseAnimation3d, Projection3d, Scene3d, Shadow3d,
        ShadowFilter3d, SourceLimits3d, SpatialSamples3d, Transform3d, TransformAnimation3d,
        Vertex3d,
    },
    scene3d_eval::{AnimatedSkinJoint3d, sample_scene3d},
    skin3d::{SkinBinding3d, SkinInfluence3d},
};

fn transform() -> Transform3d {
    Transform3d {
        translation: [0.0; 3],
        rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
    }
}

fn no_animation() -> TransformAnimation3d {
    TransformAnimation3d {
        translation: vec![],
        scale: vec![],
        rotation: vec![],
    }
}

fn fixture() -> Scene3d {
    // A small off-axis move remains wholly inside both frusta, so no clipping reorders vertices.
    let joint = AnimatedSkinJoint3d {
        parent: None,
        transform: transform(),
        animations: TransformAnimation3d {
            translation: vec![AxisTrack3d {
                axis: Axis3d::X,
                keyframes: vec![
                    Keyframe {
                        frame: 0,
                        value: 0.0,
                        easing: Easing::Linear,
                    },
                    Keyframe {
                        frame: 4,
                        value: 0.25,
                        easing: Easing::Linear,
                    },
                ],
            }],
            ..no_animation()
        },
        inverse_bind: Mat4::IDENTITY.to_columns(),
    };
    Scene3d {
        environment_asset: None,
        width: 16,
        height: 16,
        clear_rgba: [0.0, 0.0, 0.0, 1.0],
        samples: SpatialSamples3d::Center,
        meshes: vec![Mesh3d {
            id: "skin".into(),
            source: MeshSource3d::SkinnedIndexed {
                vertices: [[-0.4, -0.4, -2.0], [0.4, -0.4, -2.0], [0.0, 0.4, -2.0]]
                    .map(|position| Vertex3d {
                        position,
                        normal: [0.0, 0.0, 1.0],
                        color: [1.0; 4],
                    })
                    .to_vec(),
                triangles: vec![[0, 1, 2]],
                skin: SkinBinding3d {
                    joints: vec![joint],
                    influences: vec![
                        SkinInfluence3d {
                            joints: [0; 4],
                            weights: [1.0, 0.0, 0.0, 0.0]
                        };
                        3
                    ],
                },
            },
        }],
        materials: vec![Material3d {
            pbr: None,
            id: "mat".into(),
            base_rgba: [1.0; 4],
            alpha: AlphaMode3d::Opaque {},
            diffuse: 1.0,
            specular_rgb: [0.0; 3],
            shininess: 1.0,
            cull: CullMode3d::None,
        }],
        objects: vec![Object3d {
            id: "actor".into(),
            mesh: "skin".into(),
            material: "mat".into(),
            transform: transform(),
            animations: no_animation(),
            casts_shadow: true,
            receives_shadow: true,
        }],
        camera: Camera3d {
            focus_object: None,
            depth_of_field: None,
            atmosphere: None,
            pose: Pose3d {
                translation: [0.0; 3],
                rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
            },
            animations: PoseAnimation3d {
                translation: vec![],
                rotation: vec![],
            },
            projection: Projection3d::Orthographic { vertical_span: 2.0 },
            near: 1.0,
            far: 9.0,
        },
        ambient_rgb: [0.25; 3],
        lights: vec![DirectionalLight3d {
            position_tracks: vec![],
            emitter: None,
            id: "light".into(),
            rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
            rotation_keys: vec![],
            linear_rgb: [1.0; 3],
            intensity: 1.0,
            intensity_keys: vec![],
            shadow: Shadow3d::Orthographic {
                origin: [0.0; 3],
                origin_translation_tracks: vec![],
                vertical_span: 2.0,
                near: 1.0,
                far: 9.0,
                resolution: 16,
                bias_ndc: 0.0,
                filter: ShadowFilter3d::One,
            },
        }],
    }
}

fn prepare(
    source: &Scene3d,
    sample: FrameSample,
    budget: PreparationBudget3d,
) -> Result<PreparedScene3d, rve_render::scene3d::prepare::PreparationError3d> {
    let state = sample_scene3d(source, sample, 8, &SourceLimits3d::default(), "native").unwrap();
    PreparedScene3d::prepare(&state, budget)
}

#[test]
fn fractional_pose_deforms_camera_and_shadow_and_changes_effective_digest() {
    let source = fixture();
    let zero = prepare(
        &source,
        FrameSample::integer(0),
        PreparationBudget3d::default(),
    )
    .unwrap();
    let mid = prepare(
        &source,
        FrameSample::new(1, 1, 2).unwrap(),
        PreparationBudget3d::default(),
    )
    .unwrap();
    assert_ne!(zero.digest(), mid.digest());
    let zero_camera = zero.camera_passes()[0].vertices();
    let mid_camera = mid.camera_passes()[0].vertices();
    let zero_shadow = zero.shadow_pass().unwrap().vertices();
    let mid_shadow = mid.shadow_pass().unwrap().vertices();
    assert_eq!(zero_camera.len(), 3);
    assert_eq!(mid_camera.len(), 3);
    assert_eq!(zero_shadow.len(), 3);
    assert_eq!(mid_shadow.len(), 3);
    for index in 0..3 {
        // The same deformed mesh feeds both passes; the expected frame-1.5 move is 0.09375.
        let camera_dx = mid_camera[index].view_position[0] - zero_camera[index].view_position[0];
        let shadow_dx = mid_shadow[index].view_position[0] - zero_shadow[index].view_position[0];
        assert!((camera_dx - 0.09375).abs() < 1.0e-6);
        assert!((shadow_dx - camera_dx).abs() < 1.0e-6);
        assert_eq!(
            mid_camera[index].view_position,
            mid_shadow[index].view_position
        );
    }
    assert!(mid.stats().skin_joint_visits > 0);
    assert!(mid.stats().skin_influence_visits > 0);
}

#[test]
fn held_pose_reuses_effective_digest_and_peak_and_work_limits_reject() {
    let source = fixture();
    let at_five = prepare(
        &source,
        FrameSample::integer(5),
        PreparationBudget3d::default(),
    )
    .unwrap();
    let at_six = prepare(
        &source,
        FrameSample::integer(6),
        PreparationBudget3d::default(),
    )
    .unwrap();
    // A different scene clock alone must not split a held pose's effective geometry identity.
    assert_eq!(at_five.digest(), at_six.digest());
    assert!(
        prepare(
            &source,
            FrameSample::integer(5),
            PreparationBudget3d {
                remaining_bytes: at_five.peak_preparation_bytes() - 1,
                ..PreparationBudget3d::default()
            }
        )
        .is_err()
    );
    assert!(
        prepare(
            &source,
            FrameSample::integer(5),
            PreparationBudget3d {
                remaining_model_work: at_five.stats().model_work - 1,
                ..PreparationBudget3d::default()
            }
        )
        .is_err()
    );
}
