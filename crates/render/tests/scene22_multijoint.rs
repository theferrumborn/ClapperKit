//! Weighted two-joint skinning must match an independently authored deformed mesh.
use rve_animation::Easing;
use rve_core::{FrameSample, math3d::Mat4};
use rve_render::scene3d::{
    cpu::CpuViewport3d,
    prepare::{PreparationBudget3d, PreparedScene3d, PreparedVertex3d},
};
use rve_scene::{
    scene3d::{
        AlphaMode3d, Camera3d, CullMode3d, DirectionalLight3d, Material3d, Mesh3d, MeshSource3d,
        Object3d, Pose3d, PoseAnimation3d, Projection3d, QuaternionKeyframe3d, Scene3d, Shadow3d,
        ShadowFilter3d, SourceLimits3d, SpatialSamples3d, Transform3d, TransformAnimation3d,
        Vertex3d,
    },
    scene3d_eval::{AnimatedSkinJoint3d, sample_scene3d},
    skin3d::{SkinBinding3d, SkinInfluence3d},
};

const POSITIONS: [[f64; 3]; 3] = [[-0.4, -0.4, -2.0], [0.6, -0.4, -2.0], [0.1, 0.4, -2.0]];
const CHILD_WEIGHTS: [f64; 3] = [0.0, 1.0, 0.5];
const ROOM: u64 = 8 * 1024 * 1024;

fn transform(translation: [f64; 3]) -> Transform3d {
    Transform3d {
        translation,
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

fn inverse_translation(translation: [f64; 3]) -> [f64; 16] {
    let mut matrix = Mat4::IDENTITY.to_columns();
    matrix[12..15].copy_from_slice(&translation.map(|value| -value));
    matrix
}

fn fixture() -> Scene3d {
    // Both inverse binds are nonidentity. At bind pose their palettes are identity.
    let root = AnimatedSkinJoint3d {
        parent: None,
        transform: transform([0.25, 0.0, -2.0]),
        animations: no_animation(),
        inverse_bind: inverse_translation([0.25, 0.0, -2.0]),
    };
    let child = AnimatedSkinJoint3d {
        parent: Some(0),
        transform: transform([0.25, 0.0, 0.0]),
        animations: TransformAnimation3d {
            rotation: vec![
                QuaternionKeyframe3d {
                    frame: 0,
                    value_xyzw: [0.0, 0.0, 0.0, 1.0],
                    easing: Easing::Linear,
                },
                QuaternionKeyframe3d {
                    frame: 4,
                    value_xyzw: [0.0, 0.5, 0.0, 3.0_f64.sqrt() / 2.0],
                    easing: Easing::Linear,
                },
            ],
            ..no_animation()
        },
        inverse_bind: inverse_translation([0.5, 0.0, -2.0]),
    };
    Scene3d {
        environment_asset: None,
        width: 32,
        height: 32,
        clear_rgba: [0.0, 0.0, 0.0, 1.0],
        samples: SpatialSamples3d::Center,
        meshes: vec![Mesh3d {
            id: "weighted".into(),
            source: MeshSource3d::SkinnedIndexed {
                vertices: POSITIONS
                    .map(|position| Vertex3d {
                        position,
                        normal: [0.0, 0.0, 1.0],
                        color: [1.0; 4],
                    })
                    .to_vec(),
                triangles: vec![[0, 1, 2]],
                skin: SkinBinding3d {
                    joints: vec![root, child],
                    influences: CHILD_WEIGHTS
                        .map(|weight| SkinInfluence3d {
                            joints: [0, 1, u16::MAX, u16::MAX],
                            weights: [1.0 - weight, weight, 0.0, 0.0],
                        })
                        .to_vec(),
                },
            },
        }],
        materials: vec![Material3d {
            pbr: None,
            id: "lit".into(),
            base_rgba: [0.8, 0.35, 0.15, 1.0],
            alpha: AlphaMode3d::Opaque {},
            diffuse: 0.8,
            specular_rgb: [0.15; 3],
            shininess: 16.0,
            cull: CullMode3d::Back,
        }],
        objects: vec![Object3d {
            id: "bending".into(),
            mesh: "weighted".into(),
            material: "lit".into(),
            transform: transform([0.0; 3]),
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
        ambient_rgb: [0.2; 3],
        lights: vec![DirectionalLight3d {
            position_tracks: vec![],
            emitter: None,
            id: "key".into(),
            rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
            rotation_keys: vec![],
            linear_rgb: [1.0; 3],
            intensity: 0.7,
            intensity_keys: vec![],
            shadow: Shadow3d::Orthographic {
                origin: [0.0; 3],
                origin_translation_tracks: vec![],
                vertical_span: 2.0,
                near: 1.0,
                far: 9.0,
                resolution: 32,
                bias_ndc: 0.001,
                filter: ShadowFilter3d::One,
            },
        }],
    }
}

fn analytic_reference(source: &Scene3d, frame: f64) -> Scene3d {
    // Hand-derived blend: (1-w) I + w T(hinge) Ry(theta) T(-hinge).
    // No palette builder, skinning function, or renderer evaluator computes this oracle.
    let angle = frame.min(4.0) / 4.0 * std::f64::consts::FRAC_PI_3;
    let (sine, cosine) = angle.sin_cos();
    let vertices = POSITIONS
        .into_iter()
        .zip(CHILD_WEIGHTS)
        .map(|(position, weight)| {
            let [x, y, _] = position;
            let relative_x = x - 0.5;
            let a = 1.0 - weight + weight * cosine;
            let b = weight * sine;
            let length = a.hypot(b);
            Vertex3d {
                position: [
                    x + weight * (cosine - 1.0) * relative_x,
                    y,
                    -2.0 - weight * sine * relative_x,
                ],
                // Inverse transpose of the locally constant blended XZ matrix applied to +Z.
                normal: [b / length, 0.0, a / length],
                color: [1.0; 4],
            }
        })
        .collect();
    let mut expected = source.clone();
    expected.meshes[0].source = MeshSource3d::Indexed {
        vertices,
        triangles: vec![[0, 1, 2]],
    };
    expected
}

fn prepare(
    source: &Scene3d,
    at: FrameSample,
    budget: PreparationBudget3d,
) -> Result<PreparedScene3d, rve_render::scene3d::prepare::PreparationError3d> {
    let state = sample_scene3d(source, at, 8, &SourceLimits3d::default(), "weighted").unwrap();
    PreparedScene3d::prepare(&state, budget)
}

fn close_vertices(actual: &[PreparedVertex3d], expected: &[PreparedVertex3d]) {
    assert_eq!(
        actual.len(),
        3,
        "back-face culling must retain the front triangle"
    );
    assert_eq!(actual.len(), expected.len());
    for (actual, expected) in actual.iter().zip(expected) {
        for (a, e) in actual
            .view_position
            .iter()
            .zip(expected.view_position)
            .chain(actual.view_normal.iter().zip(expected.view_normal))
            .chain(actual.clip.iter().zip(expected.clip))
            .chain(actual.shadow_clip.iter().zip(expected.shadow_clip))
        {
            assert!((*a - e).abs() <= 2.0e-6, "{a} differs from analytic {e}");
        }
    }
}

#[test]
fn multijoint_bending_matches_analytic_geometry_normals_lighting_and_shadow() {
    let source = fixture();
    let mut rendered = Vec::new();
    for (at, frame) in [
        (FrameSample::integer(0), 0.0),
        (FrameSample::new(1, 1, 2).unwrap(), 1.5),
        (FrameSample::integer(4), 4.0),
    ] {
        let actual = prepare(&source, at, PreparationBudget3d::default()).unwrap();
        let expected = prepare(
            &analytic_reference(&source, frame),
            at,
            PreparationBudget3d::default(),
        )
        .unwrap();
        assert!(actual.camera_passes()[0].draws()[0].cull_back);
        close_vertices(
            actual.camera_passes()[0].vertices(),
            expected.camera_passes()[0].vertices(),
        );
        close_vertices(
            actual.shadow_pass().unwrap().vertices(),
            expected.shadow_pass().unwrap().vertices(),
        );
        let actual_image = CpuViewport3d::render(&actual, ROOM).unwrap();
        let expected_image = CpuViewport3d::render(&expected, ROOM).unwrap();
        assert!(actual_image.stats().camera_written_samples > 0);
        assert!(actual_image.stats().shadow_written_samples > 0);
        let maximum = actual_image
            .linear_premultiplied()
            .iter()
            .zip(expected_image.linear_premultiplied())
            .flat_map(|(a, e)| a.iter().zip(e).map(|(a, e)| (a - e).abs()))
            .fold(0.0_f32, f32::max);
        assert!(maximum <= 2.0e-5, "lit/shadowed pixels differ by {maximum}");
        rendered.push(actual_image.linear_premultiplied().to_vec());
    }
    assert_ne!(
        rendered[0], rendered[2],
        "joint rotation must affect rendered output"
    );
}

#[test]
fn multijoint_held_pose_identity_and_preparation_budgets_are_stable() {
    let source = fixture();
    let at_four = prepare(
        &source,
        FrameSample::integer(4),
        PreparationBudget3d::default(),
    )
    .unwrap();
    let at_six = prepare(
        &source,
        FrameSample::integer(6),
        PreparationBudget3d::default(),
    )
    .unwrap();
    let at_zero = prepare(
        &source,
        FrameSample::integer(0),
        PreparationBudget3d::default(),
    )
    .unwrap();
    assert_eq!(at_four.digest(), at_six.digest());
    assert_ne!(at_zero.digest(), at_four.digest());
    assert!(at_four.stats().skin_joint_visits >= 4);
    assert!(
        prepare(
            &source,
            FrameSample::integer(4),
            PreparationBudget3d {
                remaining_bytes: at_four.peak_preparation_bytes() - 1,
                ..PreparationBudget3d::default()
            }
        )
        .is_err()
    );
    assert!(
        prepare(
            &source,
            FrameSample::integer(4),
            PreparationBudget3d {
                remaining_model_work: at_four.stats().model_work - 1,
                ..PreparationBudget3d::default()
            }
        )
        .is_err()
    );
}
