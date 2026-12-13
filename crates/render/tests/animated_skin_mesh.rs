//! Exercise scene-clock sampling through the programmatic skinned mesh adapter.
use rve_animation::{Easing, Keyframe};
use rve_core::{FrameSample, math3d::Mat4, skinning::SkinVertex};
use rve_render::scene3d::mesh::{generate_animated_skinned_mesh, generate_skinned_mesh};
use rve_scene::scene3d::{
    Axis3d, AxisTrack3d, MeshSource3d, SourceLimits3d, Transform3d, TransformAnimation3d, Vertex3d,
};
use rve_scene::scene3d_eval::{AnimatedSkinJoint3d, sample_skin_palette3d};
use rve_scene::skin3d::{SkinBinding3d, SkinInfluence3d};

#[test]
fn fractional_animation_drives_weighted_mesh_positions_and_preserves_topology() {
    let limits = SourceLimits3d::default();
    let joint = AnimatedSkinJoint3d {
        parent: None,
        transform: Transform3d {
            translation: [0.0; 3],
            rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
        },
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
                        value: 4.0,
                        easing: Easing::Linear,
                    },
                ],
            }],
            scale: vec![],
            rotation: vec![],
        },
        inverse_bind: Mat4::IDENTITY.to_columns(),
    };
    let vertices: Vec<Vertex3d> = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]]
        .into_iter()
        .map(|position| Vertex3d {
            position,
            normal: [0., 0., 1.],
            color: [1.; 4],
        })
        .collect();
    let influences: Vec<SkinVertex> = vertices
        .iter()
        .map(|v| SkinVertex {
            position: v.position,
            joints: [0; 4],
            weights: [1., 0., 0., 0.],
        })
        .collect();
    let source = MeshSource3d::Indexed {
        vertices,
        triangles: vec![[0, 1, 2]],
    };
    let binding = SkinBinding3d {
        joints: vec![joint.clone()],
        influences: influences
            .iter()
            .map(|influence| SkinInfluence3d {
                joints: influence.joints,
                weights: influence.weights,
            })
            .collect(),
    };
    let palette = sample_skin_palette3d(
        &[joint],
        FrameSample::new(1, 1, 2).unwrap(),
        5,
        &limits,
        1024 * 1024,
        "skin",
    )
    .unwrap();
    let mesh = generate_skinned_mesh(&source, &influences, &palette, &limits, 1024 * 1024, "mesh")
        .unwrap();
    // Translation is evaluated at frame 1.5 and acts before any object transform.
    assert_eq!(mesh.vertices()[0].position, [1.5, 0., 0.]);
    assert_eq!(mesh.vertices()[1].position, [2.5, 0., 0.]);
    assert_eq!(mesh.triangles(), &[[0, 1, 2]]);
    let direct = generate_animated_skinned_mesh(
        &source,
        &binding,
        FrameSample::new(1, 1, 2).unwrap(),
        5,
        &limits,
        1024 * 1024,
        "mesh",
    )
    .unwrap();
    assert_eq!(direct.vertices(), mesh.vertices());
    assert_eq!(direct.triangles(), mesh.triangles());
    // No palette plus mesh output can fit in this tiny shared allowance.
    assert!(
        generate_animated_skinned_mesh(
            &source,
            &binding,
            FrameSample::integer(0),
            5,
            &limits,
            1,
            "mesh"
        )
        .is_err()
    );
    let mut invalid = binding.clone();
    invalid.influences[0].joints[0] = 4;
    assert!(
        generate_animated_skinned_mesh(
            &source,
            &invalid,
            FrameSample::integer(0),
            5,
            &limits,
            1024 * 1024,
            "mesh"
        )
        .is_err()
    );
    // The palette fits, but it must share the allowance with the larger output mesh.
    let mut large = source.clone();
    let MeshSource3d::Indexed { vertices, .. } = &mut large else {
        unreachable!()
    };
    vertices.resize(256, vertices[0]);
    let mut large_binding = binding.clone();
    large_binding
        .influences
        .resize(256, large_binding.influences[0]);
    assert!(
        sample_skin_palette3d(
            &large_binding.joints,
            FrameSample::integer(0),
            5,
            &limits,
            4096,
            "skin"
        )
        .is_ok()
    );
    assert!(
        generate_animated_skinned_mesh(
            &large,
            &large_binding,
            FrameSample::integer(0),
            5,
            &limits,
            4096,
            "mesh"
        )
        .is_err()
    );
}
