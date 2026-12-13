//! Opt-in source-plane provenance, resource and identity checks.
use super::*;
use rve_core::FrameSample;
use rve_scene::{
    scene3d::{Scene3d, SourceLimits3d},
    scene3d_eval::sample_scene3d,
    texture3d::{MaterialTextureBinding3d, MeshUvBinding3d, TextureBindings3d},
};
use serde_json::json;

pub(in crate::scene3d) fn fixture(samples: &str) -> (Scene3d, TextureBindings3d) {
    let scene = serde_json::from_value(json!({
        "width":64,"height":64,"clear_rgba":[0,0,0,0],"samples":samples,
        "meshes":[{"id":"mesh","source":{"type":"indexed","vertices":[
            {"position":[-4,0,-2],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[0,-0.8,-4],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[0,0.8,-4],"normal":[0,0,1],"color":[1,1,1,1]}
        ],"triangles":[[0,1,2]]}}],
        "materials":[
            {"id":"mat","base_rgba":[1,1,1,1],"alpha":{"type":"opaque"},"diffuse":1,"specular_rgb":[0,0,0],"shininess":1,"cull":"none"},
            {"id":"plain","base_rgba":[1,1,1,1],"alpha":{"type":"opaque"},"diffuse":1,"specular_rgb":[0,0,0],"shininess":1,"cull":"none"}],
        "objects":[
            {"id":"a","mesh":"mesh","material":"mat","transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},"animations":{"translation":[],"scale":[],"rotation":[]},"casts_shadow":false,"receives_shadow":false},
            {"id":"b","mesh":"mesh","material":"plain","transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},"animations":{"translation":[],"scale":[],"rotation":[]},"casts_shadow":false,"receives_shadow":false},
            {"id":"c","mesh":"mesh","material":"mat","transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},"animations":{"translation":[],"scale":[],"rotation":[]},"casts_shadow":false,"receives_shadow":false}],
        "camera":{"pose":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1]},"animations":{"translation":[],"rotation":[]},"projection":{"type":"perspective","vertical_fov_degrees":90},"near":1,"far":9},"ambient_rgb":[1,1,1],"lights":[]
    })).unwrap();
    let bindings = TextureBindings3d {
        normal_maps: vec![],
        mesh_uvs: vec![MeshUvBinding3d {
            tangents: vec![],
            mesh: "mesh".into(),
            uv: vec![[0., 0.], [1., 0.], [1., 1.]],
        }],
        metallic_roughness: vec![],
        emissive: vec![],
        materials: vec![MaterialTextureBinding3d {
            material: "mat".into(),
            asset: "texture".into(),
        }],
    };
    (scene, bindings)
}

#[test]
fn clipped_fans_share_source_planes_across_passes_and_interleaved_draws() {
    for samples in ["center", "fixed4"] {
        let (scene, bindings) = fixture(samples);
        let state = sample_scene3d(
            &scene,
            FrameSample::integer(0),
            1,
            &SourceLimits3d::default(),
            "footprint",
        )
        .unwrap();
        let prepared = PreparedScene3d::prepare_with_texture_footprints(
            &state,
            &bindings,
            PreparationBudget3d::default(),
        )
        .unwrap();
        let uv = PreparedScene3d::prepare_with_texture_uvs(
            &state,
            &bindings,
            PreparationBudget3d::default(),
        )
        .unwrap();
        assert_eq!(prepared.uv().scene().digest(), uv.scene().digest());
        for pass in 0..state.samples().count() as usize {
            assert_eq!(prepared.planes(pass).unwrap().len(), 2);
            assert_eq!(
                prepared.mapping(pass).unwrap(),
                &[Some(0), Some(0), None, None, Some(1), Some(1)]
            );
            assert_eq!(
                prepared.uv().draw_bindings(pass).unwrap(),
                &[Some(0), None, Some(0)]
            );
            let plane = &prepared.planes(pass).unwrap()[0];
            // Independently reconstruct perspective interpolation inside both clipped fans.
            let vertices = prepared.uv().scene().camera_passes()[pass].vertices();
            for triangle in vertices[..6].chunks_exact(3) {
                let screen: [[f64; 2]; 3] = std::array::from_fn(|i| {
                    let clip = triangle[i].clip.map(f64::from);
                    [
                        32.0 * (1.0 + clip[0] / clip[3]),
                        32.0 * (1.0 - clip[1] / clip[3]),
                    ]
                });
                let point = [0, 1].map(|axis| screen.iter().map(|p| p[axis]).sum::<f64>() / 3.0);
                let reciprocal = triangle
                    .iter()
                    .map(|v| 1.0 / f64::from(v.clip[3]))
                    .sum::<f64>();
                let expected = [0, 1].map(|channel| {
                    triangle
                        .iter()
                        .map(|v| {
                            let uv = if channel == 0 {
                                v.view_position[3]
                            } else {
                                v.view_normal[3]
                            };
                            f64::from(uv) / f64::from(v.clip[3])
                        })
                        .sum::<f64>()
                        / reciprocal
                });
                let sample = plane.sample(point).unwrap();
                for (channel, expected_uv) in expected.iter().enumerate() {
                    assert!((sample.uv[channel] - *expected_uv).abs() < 2e-5);
                    let epsilon = 1e-4;
                    let dx = plane.sample([point[0] + epsilon, point[1]]).unwrap().uv[channel];
                    let dy = plane.sample([point[0], point[1] + epsilon]).unwrap().uv[channel];
                    assert!(
                        ((dx - sample.uv[channel]) / epsilon - sample.dx[channel]).abs() < 1e-6
                    );
                    assert!(
                        ((dy - sample.uv[channel]) / epsilon - sample.dy[channel]).abs() < 1e-6
                    );
                }
            }
        }
    }
}

#[test]
fn exact_budget_and_source_identity_are_enforced() {
    let (scene, mut bindings) = fixture("center");
    let state = sample_scene3d(
        &scene,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "footprint",
    )
    .unwrap();
    let first = PreparedScene3d::prepare_with_texture_footprints(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let bytes = first.peak_preparation_bytes();
    let work = first.uv().scene().stats().model_work;
    let exact = PreparationBudget3d {
        remaining_bytes: bytes,
        remaining_model_work: work,
    };
    let repeated =
        PreparedScene3d::prepare_with_texture_footprints(&state, &bindings, exact).unwrap();
    assert_eq!(first.digest(), repeated.digest());
    assert!(
        PreparedScene3d::prepare_with_texture_footprints(
            &state,
            &bindings,
            PreparationBudget3d {
                remaining_bytes: bytes - 1,
                ..exact
            }
        )
        .is_err()
    );
    assert!(
        PreparedScene3d::prepare_with_texture_footprints(
            &state,
            &bindings,
            PreparationBudget3d {
                remaining_model_work: work - 1,
                ..exact
            }
        )
        .is_err()
    );
    bindings.mesh_uvs[0].uv[1][0] = 0.75;
    let altered = PreparedScene3d::prepare_with_texture_footprints(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    assert_ne!(first.digest(), altered.digest());
}

#[test]
fn invisible_ill_conditioned_source_does_not_solve_and_empty_bindings_map_none() {
    let (mut scene, bindings) = fixture("center");
    // A source projected to a single outside point has a singular plane but emits no fan.
    if let rve_scene::scene3d::MeshSource3d::Indexed { vertices, .. } = &mut scene.meshes[0].source
    {
        for vertex in vertices {
            vertex.position = [100.0, 0.0, -2.0];
        }
    } else {
        panic!("expected indexed mesh");
    }
    let state = sample_scene3d(
        &scene,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "footprint",
    )
    .unwrap();
    let prepared = PreparedScene3d::prepare_with_texture_footprints(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    assert!(prepared.planes(0).unwrap().is_empty());
    assert!(prepared.mapping(0).unwrap().is_empty());

    let (scene, _) = fixture("center");
    let state = sample_scene3d(
        &scene,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "footprint",
    )
    .unwrap();
    let empty = TextureBindings3d {
        normal_maps: vec![],
        mesh_uvs: vec![],
        metallic_roughness: vec![],
        emissive: vec![],
        materials: vec![],
    };
    let prepared = PreparedScene3d::prepare_with_texture_footprints(
        &state,
        &empty,
        PreparationBudget3d::default(),
    )
    .unwrap();
    assert!(prepared.planes(0).unwrap().is_empty());
    assert_eq!(prepared.mapping(0).unwrap(), &[None; 6]);
}

#[test]
fn shadow_only_geometry_has_no_camera_footprint() {
    let (mut scene, bindings) = fixture("center");
    scene.objects.truncate(1);
    scene.objects[0].casts_shadow = true;
    scene.camera.pose.translation = [100.0, 0.0, 0.0];
    scene.lights.push(serde_json::from_value(json!({"id":"light",
        "rotation_xyzw":[0,0,0,1],"rotation_keys":[],"linear_rgb":[1,1,1],"intensity":1,"intensity_keys":[],
        "shadow":{"type":"orthographic","origin":[0,0,2],"origin_translation_tracks":[],"vertical_span":12,"near":0.1,"far":10,"resolution":64,"bias_ndc":0.001,"filter":"one"}})).unwrap());
    let state = sample_scene3d(
        &scene,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "footprint",
    )
    .unwrap();
    let prepared = PreparedScene3d::prepare_with_texture_footprints(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    assert!(
        !prepared
            .uv()
            .scene()
            .shadow_pass()
            .unwrap()
            .vertices()
            .is_empty()
    );
    assert!(prepared.planes(0).unwrap().is_empty());
    assert!(prepared.mapping(0).unwrap().is_empty());
}

#[test]
fn empty_scene_has_empty_footprint_arrays() {
    let (mut scene, _) = fixture("center");
    scene.objects.clear();
    scene.meshes.clear();
    scene.materials.clear();
    let empty = TextureBindings3d {
        normal_maps: vec![],
        mesh_uvs: vec![],
        metallic_roughness: vec![],
        emissive: vec![],
        materials: vec![],
    };
    let state = sample_scene3d(
        &scene,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "footprint",
    )
    .unwrap();
    let prepared = PreparedScene3d::prepare_with_texture_footprints(
        &state,
        &empty,
        PreparationBudget3d::default(),
    )
    .unwrap();
    assert!(prepared.planes(0).unwrap().is_empty());
    assert!(prepared.mapping(0).unwrap().is_empty());
}
