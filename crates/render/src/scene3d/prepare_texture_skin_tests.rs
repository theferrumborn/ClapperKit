//! UV carrier regression for animated skinned native meshes; no texture is rendered.

use super::*;
use rve_core::FrameSample;
use rve_scene::{
    scene3d::{Scene3d, SourceLimits3d},
    scene3d_eval::sample_scene3d,
    texture3d::{MaterialTextureBinding3d, MeshUvBinding3d, TextureBindings3d},
};
use serde_json::json;

#[test]
fn animated_skin_moves_positions_without_changing_uv_vertex_association() {
    // Identity inverse bind and one translating joint give an independently known displacement.
    let scene: Scene3d = serde_json::from_value(json!({
        "width":64,"height":64,"clear_rgba":[0,0,0,0],"samples":"center",
        "meshes":[{"id":"mesh","source":{"type":"skinned_indexed",
            "vertices":[
                {"position":[-0.8,-0.8,-4],"normal":[0,0,1],"color":[1,1,1,1]},
                {"position":[0.8,-0.8,-4],"normal":[0,0,1],"color":[1,1,1,1]},
                {"position":[0,0.8,-4],"normal":[0,0,1],"color":[1,1,1,1]}
            ],"triangles":[[0,1,2]],
            "skin":{
                "joints":[{"parent":null,
                    "transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
                    "animations":{"translation":[{"axis":"x","keyframes":[
                        {"frame":0,"value":0},{"frame":10,"value":0.5}
                    ]}],"scale":[],"rotation":[]},
                    "inverse_bind":[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]
                }],
                "influences":[
                    {"joints":[0,65535,65535,65535],"weights":[1,0,0,0]},
                    {"joints":[0,65535,65535,65535],"weights":[1,0,0,0]},
                    {"joints":[0,65535,65535,65535],"weights":[1,0,0,0]}
                ]
            }
        }}],
        "materials":[{"id":"mat","base_rgba":[1,1,1,1],"alpha":{"type":"opaque"},
            "diffuse":1,"specular_rgb":[0,0,0],"shininess":1,"cull":"none"}],
        "objects":[{"id":"object","mesh":"mesh","material":"mat",
            "transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
            "animations":{"translation":[],"scale":[],"rotation":[]},
            "casts_shadow":false,"receives_shadow":false}],
        "camera":{"pose":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1]},
            "animations":{"translation":[],"rotation":[]},
            "projection":{"type":"orthographic","vertical_span":4},"near":1,"far":9},
        "ambient_rgb":[1,1,1],"lights":[]
    }))
    .unwrap();
    let original = scene.clone();
    let bindings = TextureBindings3d {
        normal_maps: vec![],
        mesh_uvs: vec![MeshUvBinding3d {
            tangents: vec![],
            mesh: "mesh".into(),
            uv: vec![[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]],
        }],
        metallic_roughness: vec![],
        emissive: vec![],
        materials: vec![MaterialTextureBinding3d {
            material: "mat".into(),
            asset: "texture".into(),
        }],
    };
    let prepare = |frame| {
        let state = sample_scene3d(
            &scene,
            FrameSample::integer(frame),
            11,
            &SourceLimits3d::default(),
            "skinned UV",
        )
        .unwrap();
        PreparedScene3d::prepare_with_texture_uvs(&state, &bindings, PreparationBudget3d::default())
            .unwrap()
    };
    let initial = prepare(0);
    let moved = prepare(10);
    let before = initial.test_scene().camera_passes()[0].vertices();
    let after = moved.test_scene().camera_passes()[0].vertices();
    assert_eq!(before.len(), 3);
    assert_eq!(after.len(), 3);
    // Match using each unique authored UV rather than relying on clipped fan ordering.
    for authored_uv in [[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]] {
        let find = |vertices: &[PreparedVertex3d]| {
            let mut matches = vertices
                .iter()
                .filter(|vertex| [vertex.view_position[3], vertex.view_normal[3]] == authored_uv);
            let vertex = *matches.next().expect("authored UV must be present");
            assert!(matches.next().is_none(), "authored UV must be unique");
            vertex
        };
        let first = find(before);
        let second = find(after);
        assert!((second.view_position[0] - first.view_position[0] - 0.5).abs() < 1e-6);
        assert!((second.view_position[1] - first.view_position[1]).abs() < 1e-6);
        assert!((second.view_position[2] - first.view_position[2]).abs() < 1e-6);
    }
    // Preparing either frame leaves the editable source and its UV declarations untouched.
    assert_eq!(scene, original);
    assert_eq!(
        bindings.mesh_uvs[0].uv,
        [[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]]
    );

    let mut normal_scene = scene.clone();
    normal_scene.materials[0].pbr = Some(rve_scene::scene3d::PbrMaterial3d {
        metallic: 0.0,
        roughness: 1.0,
        emissive_rgb: [0.0; 3],
        normal_scale: 1.0,
        ..Default::default()
    });
    let MeshSource3d::SkinnedIndexed { skin, .. } = &mut normal_scene.meshes[0].source else {
        panic!("fixture must be skinned");
    };
    let half = std::f64::consts::FRAC_1_SQRT_2;
    skin.joints[0].animations.rotation = vec![
        rve_scene::scene3d::QuaternionKeyframe3d {
            frame: 0,
            value_xyzw: [0.0, 0.0, 0.0, 1.0],
            easing: rve_scene::Easing::Linear,
        },
        rve_scene::scene3d::QuaternionKeyframe3d {
            frame: 10,
            value_xyzw: [0.0, 0.0, half, half],
            easing: rve_scene::Easing::Linear,
        },
    ];
    let mut normal_bindings = bindings.clone();
    normal_bindings.mesh_uvs[0].tangents = vec![[1.0, 0.0, 0.0, 1.0]; 3];
    normal_bindings.normal_maps.push(MaterialTextureBinding3d {
        material: "mat".into(),
        asset: "normal".into(),
    });
    let frame = |frame| {
        let state = sample_scene3d(
            &normal_scene,
            FrameSample::integer(frame),
            11,
            &SourceLimits3d::default(),
            "skin tangent",
        )
        .unwrap();
        PreparedScene3d::prepare_with_texture_uvs(
            &state,
            &normal_bindings,
            PreparationBudget3d::default(),
        )
        .unwrap()
    };
    let bind_pose = frame(0);
    let rotated = frame(10);
    for value in bind_pose.tangents(0).unwrap() {
        assert!((value[0] - 1.0).abs() < 1e-6 && value[1].abs() < 1e-6);
    }
    for value in rotated.tangents(0).unwrap() {
        assert!(value[0].abs() < 1e-6 && (value[1] - 1.0).abs() < 1e-6);
        assert_eq!(value[3], 1.0);
    }
    assert_ne!(bind_pose.digest(), rotated.digest());

    // Different joint reflections at triangle vertices cannot define one tangent frame.
    let mut folded_scene = normal_scene.clone();
    let MeshSource3d::SkinnedIndexed { skin, .. } = &mut folded_scene.meshes[0].source else {
        panic!("fixture must be skinned");
    };
    let mut reflected_joint = skin.joints[0].clone();
    reflected_joint.transform.scale = [-1.0, 1.0, 1.0];
    skin.joints.push(reflected_joint);
    skin.influences[1].joints[0] = 1;
    let folded = sample_scene3d(
        &folded_scene,
        FrameSample::integer(0),
        11,
        &SourceLimits3d::default(),
        "folded skin",
    )
    .unwrap();
    let error = PreparedScene3d::prepare_with_texture_uvs(
        &folded,
        &normal_bindings,
        PreparationBudget3d::default(),
    )
    .err()
    .unwrap();
    assert!(error.message.contains("inconsistent deformed handedness"));
}
