//! Skin reflections retain authored index winding independently of outer-object reflection.
use rve_core::{FrameSample, math3d::Mat4};
use rve_render::scene3d::{
    cpu::CpuViewport3d,
    prepare::{PreparationBudget3d, PreparedScene3d, PreparedVertex3d},
};
use rve_scene::{
    scene3d::{
        AlphaMode3d, Camera3d, CullMode3d, DirectionalLight3d, Material3d, Mesh3d, MeshSource3d,
        Object3d, Pose3d, PoseAnimation3d, Projection3d, Scene3d, Shadow3d, ShadowFilter3d,
        SourceLimits3d, SpatialSamples3d, Transform3d, TransformAnimation3d, Vertex3d,
    },
    scene3d_eval::{AnimatedSkinJoint3d, sample_scene3d},
    skin3d::{SkinBinding3d, SkinInfluence3d},
};

const ROOM: u64 = 8 * 1024 * 1024;
const POSITIONS: [[f64; 3]; 3] = [[-0.4, -0.4, -2.0], [0.4, -0.4, -2.0], [0.0, 0.4, -2.0]];

fn transform(reflected: bool) -> Transform3d {
    Transform3d {
        translation: [0.0; 3],
        rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
        scale: [if reflected { -1.0 } else { 1.0 }, 1.0, 1.0],
    }
}

fn no_animation() -> TransformAnimation3d {
    TransformAnimation3d {
        translation: vec![],
        scale: vec![],
        rotation: vec![],
    }
}

fn fixture(joint_reflected: bool, object_reflected: bool, cull: CullMode3d) -> Scene3d {
    let component = std::f64::consts::FRAC_1_SQRT_2;
    Scene3d {
        environment_asset: None,
        width: 32,
        height: 32,
        clear_rgba: [0.0, 0.0, 0.0, 1.0],
        samples: SpatialSamples3d::Center,
        meshes: vec![Mesh3d {
            id: "reflected-skin".into(),
            source: MeshSource3d::SkinnedIndexed {
                vertices: POSITIONS
                    .map(|position| Vertex3d {
                        position,
                        // A nonzero X component distinguishes the normal reflection from +Z.
                        normal: [component, 0.0, component],
                        color: [1.0; 4],
                    })
                    .to_vec(),
                triangles: vec![[0, 1, 2]],
                skin: SkinBinding3d {
                    joints: vec![AnimatedSkinJoint3d {
                        parent: None,
                        transform: transform(joint_reflected),
                        animations: no_animation(),
                        inverse_bind: Mat4::IDENTITY.to_columns(),
                    }],
                    influences: vec![
                        SkinInfluence3d {
                            joints: [0, u16::MAX, u16::MAX, u16::MAX],
                            weights: [1.0, 0.0, 0.0, 0.0],
                        };
                        3
                    ],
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
            cull,
        }],
        objects: vec![Object3d {
            id: "subject".into(),
            mesh: "reflected-skin".into(),
            material: "lit".into(),
            transform: transform(object_reflected),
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

fn baked_reference(source: &Scene3d, joint_reflected: bool) -> Scene3d {
    let component = std::f64::consts::FRAC_1_SQRT_2;
    let sign = if joint_reflected { -1.0 } else { 1.0 };
    let mut baked = source.clone();
    // Bake only the skin transform. Preserve triangle indices and the same outer
    // object transform so its independent winding compensation remains present.
    baked.meshes[0].source = MeshSource3d::Indexed {
        vertices: POSITIONS
            .map(|[x, y, z]| Vertex3d {
                position: [sign * x, y, z],
                normal: [sign * component, 0.0, component],
                color: [1.0; 4],
            })
            .to_vec(),
        triangles: vec![[0, 1, 2]],
    };
    baked
}

fn prepare(source: &Scene3d) -> PreparedScene3d {
    let state = sample_scene3d(
        source,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "skin",
    )
    .unwrap();
    PreparedScene3d::prepare(&state, PreparationBudget3d::default()).unwrap()
}

fn compare_vertices(actual: &[PreparedVertex3d], expected: &[PreparedVertex3d], count: usize) {
    assert_eq!(actual.len(), count);
    assert_eq!(expected.len(), count);
    for (actual, expected) in actual.iter().zip(expected) {
        for (a, e) in actual
            .view_position
            .iter()
            .zip(expected.view_position)
            .chain(actual.view_normal.iter().zip(expected.view_normal))
            .chain(actual.clip.iter().zip(expected.clip))
            .chain(actual.shadow_clip.iter().zip(expected.shadow_clip))
        {
            assert!(
                (*a - e).abs() <= 2.0e-6,
                "prepared attribute {a} differs from baked {e}"
            );
        }
    }
}

#[test]
fn skin_and_object_reflections_match_baked_winding_normals_and_lit_pixels() {
    for joint_reflected in [false, true] {
        for object_reflected in [false, true] {
            for cull in [CullMode3d::Back, CullMode3d::None] {
                let source = fixture(joint_reflected, object_reflected, cull);
                let actual = prepare(&source);
                let expected = prepare(&baked_reference(&source, joint_reflected));
                // Outer parity compensates only the outer transform, so a skin
                // reflection remains back-facing even when both transforms reflect.
                let retained = cull == CullMode3d::None || !joint_reflected;
                let count = if retained { 3 } else { 0 };
                compare_vertices(
                    actual.camera_passes()[0].vertices(),
                    expected.camera_passes()[0].vertices(),
                    count,
                );
                compare_vertices(
                    actual.shadow_pass().unwrap().vertices(),
                    expected.shadow_pass().unwrap().vertices(),
                    count,
                );
                let actual_image = CpuViewport3d::render(&actual, ROOM).unwrap();
                let expected_image = CpuViewport3d::render(&expected, ROOM).unwrap();
                assert_eq!(
                    actual_image.stats().camera_written_samples,
                    expected_image.stats().camera_written_samples
                );
                assert_eq!(
                    actual_image.stats().shadow_written_samples,
                    expected_image.stats().shadow_written_samples
                );
                if retained {
                    // In particular every two-sided case must contain geometry;
                    // equal empty images would miss normal and transform errors.
                    assert!(actual_image.stats().camera_written_samples > 0);
                    assert!(actual_image.stats().shadow_written_samples > 0);
                } else {
                    assert_eq!(actual_image.stats().camera_written_samples, 0);
                    assert_eq!(actual_image.stats().shadow_written_samples, 0);
                }
                let maximum = actual_image
                    .linear_premultiplied()
                    .iter()
                    .zip(expected_image.linear_premultiplied())
                    .flat_map(|(a, e)| a.iter().zip(e).map(|(a, e)| (a - e).abs()))
                    .fold(0.0_f32, f32::max);
                assert!(
                    maximum <= 2.0e-5,
                    "reflections {joint_reflected}/{object_reflected}, cull {cull:?}: pixel difference {maximum}"
                );
            }
        }
    }
}
