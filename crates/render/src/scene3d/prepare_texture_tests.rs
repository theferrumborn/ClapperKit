//! Technical UV transport tests; this is not a scene-format or texture-rendering test.

use super::*;
use rve_core::FrameSample;
use rve_scene::{
    scene3d::{Scene3d, SourceLimits3d},
    scene3d_eval::sample_scene3d,
    texture3d::{MaterialTextureBinding3d, MeshUvBinding3d, TextureBindings3d},
};
use serde_json::json;

fn fixture() -> Scene3d {
    // One vertex lies outside the left frustum plane; differing depths exercise perspective.
    serde_json::from_value(json!({
        "width":64,"height":64,"clear_rgba":[0,0,0,0],"samples":"center",
        "meshes":[{"id":"mesh","source":{"type":"indexed","vertices":[
            {"position":[-4,0,-2],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[0,-0.8,-4],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[0,0.8,-4],"normal":[0,0,1],"color":[1,1,1,1]}
        ],"triangles":[[0,1,2]]}}],
        "materials":[{"id":"mat","base_rgba":[1,1,1,1],"alpha":{"type":"opaque"},
            "diffuse":1,"specular_rgb":[0,0,0],"shininess":1,"cull":"none"}],
        "objects":[{"id":"object","mesh":"mesh","material":"mat",
            "transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
            "animations":{"translation":[],"scale":[],"rotation":[]},
            "casts_shadow":false,"receives_shadow":false}],
        "camera":{"pose":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1]},
            "animations":{"translation":[],"rotation":[]},
            "projection":{"type":"perspective","vertical_fov_degrees":90},"near":1,"far":9},
        "ambient_rgb":[1,1,1],"lights":[]
    }))
    .unwrap()
}

fn bindings() -> TextureBindings3d {
    TextureBindings3d {
        normal_maps: vec![],
        mesh_uvs: vec![MeshUvBinding3d {
            tangents: vec![],
            mesh: "mesh".into(),
            uv: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]],
        }],
        metallic_roughness: vec![],
        emissive: vec![],
        materials: vec![MaterialTextureBinding3d {
            material: "mat".into(),
            asset: "texture".into(),
        }],
    }
}

#[test]
fn normal_tangents_follow_clipped_vertices_and_change_geometry_identity() {
    let mut scene = fixture();
    scene.materials[0].pbr = Some(rve_scene::scene3d::PbrMaterial3d {
        metallic: 0.0,
        roughness: 1.0,
        emissive_rgb: [0.0; 3],
        normal_scale: 1.0,
        ..Default::default()
    });
    let mut bindings = bindings();
    bindings.normal_maps.push(MaterialTextureBinding3d {
        material: "mat".into(),
        asset: "normal".into(),
    });
    bindings.mesh_uvs[0].tangents = vec![
        [1.0, 0.0, 0.0, 1.0],
        [0.0, 1.0, 0.0, 1.0],
        [0.0, 1.0, 0.0, 1.0],
    ];
    let state = sample_scene3d(
        &scene,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "normal clip",
    )
    .unwrap();
    let simple = PreparedScene3d::prepare_with_texture_uvs(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let filtered = PreparedScene3d::prepare_with_texture_footprints(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let vertices = simple.scene().camera_passes()[0].vertices();
    let tangents = simple.tangents(0).unwrap();
    assert!(vertices.len() > 3, "left-edge clipping should create a fan");
    assert_eq!(vertices.len(), tangents.len());
    assert_eq!(tangents, filtered.uv().tangents(0).unwrap());
    for (vertex, tangent) in vertices.iter().zip(tangents) {
        let u = vertex.view_position[3];
        assert!((tangent[0] - (1.0 - u)).abs() < 1.0e-6);
        assert!((tangent[1] - u).abs() < 1.0e-6);
        assert_eq!(tangent[2..], [0.0, 1.0]);
    }
    let previous = simple.digest();
    bindings.mesh_uvs[0].tangents[0][3] = -1.0;
    assert!(
        PreparedScene3d::prepare_with_texture_uvs(
            &state,
            &bindings,
            PreparationBudget3d::default()
        )
        .is_err()
    );
    // A changed tangent direction with consistent triangle handedness is a valid distinct frame.
    bindings.mesh_uvs[0].tangents[0] = [-1.0, 0.0, 0.0, 1.0];
    let changed = PreparedScene3d::prepare_with_texture_uvs(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    assert_ne!(changed.digest(), previous);
    assert!(
        PreparedScene3d::prepare_with_texture_uvs(
            &state,
            &bindings,
            PreparationBudget3d {
                remaining_bytes: 1,
                remaining_model_work: u64::MAX
            }
        )
        .is_err()
    );
}

#[test]
fn draw_binding_maps_both_roles_and_preserves_data_only_uvs() {
    let scene = fixture();
    let state = sample_scene3d(
        &scene,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "packed UV",
    )
    .unwrap();
    let mut sources = bindings();
    let base =
        PreparedScene3d::prepare_with_texture_uvs(&state, &sources, PreparationBudget3d::default())
            .unwrap();
    assert_eq!(base.texture_roles(0), (Some(0), None, None, None));
    assert_eq!(base.texture_roles(1), (None, None, None, None));
    let base_identity = material_binding_identity(&sources);

    sources.metallic_roughness.push(MaterialTextureBinding3d {
        material: "mat".into(),
        asset: "packed".into(),
    });
    let combined = PreparedScene3d::prepare_with_texture_footprints(
        &state,
        &sources,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let uv = combined.uv();
    let index = uv.draw_bindings(0).unwrap()[0].unwrap();
    assert_eq!(index, 0);
    assert_eq!(uv.texture_roles(index), (Some(0), Some(1), None, None));
    assert_eq!(uv.texture_roles(1), (Some(0), Some(1), None, None));
    assert_ne!(material_binding_identity(&sources), base_identity);
    assert!(!base.matches_material_bindings(&sources));

    sources.emissive.push(MaterialTextureBinding3d {
        material: "mat".into(),
        asset: "emissive".into(),
    });
    let three =
        PreparedScene3d::prepare_with_texture_uvs(&state, &sources, PreparationBudget3d::default())
            .unwrap();
    for index in 0..3 {
        assert_eq!(
            three.texture_roles(index),
            (Some(0), Some(1), Some(2), None)
        );
    }
    assert!(!combined.uv().matches_material_bindings(&sources));
    sources.emissive.clear();

    // A material with only the data map still receives UVs and a footprint.
    sources.materials.clear();
    let packed_only = PreparedScene3d::prepare_with_texture_footprints(
        &state,
        &sources,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let uv = packed_only.uv();
    let index = uv.draw_bindings(0).unwrap()[0].unwrap();
    assert_eq!(uv.texture_roles(index), (None, Some(0), None, None));
    assert!(uv.matches_material_bindings(&sources));
    assert!(packed_only.mapping(0).unwrap().iter().any(Option::is_some));
}

#[test]
fn clipped_perspective_triangle_retains_indexed_uvs_in_both_fan_triangles() {
    let scene = fixture();
    let state = sample_scene3d(
        &scene,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "uv",
    )
    .unwrap();
    let prepared = PreparedScene3d::prepare_with_texture_uvs(
        &state,
        &bindings(),
        PreparationBudget3d::default(),
    )
    .unwrap();
    let vertices = prepared.test_scene().camera_passes()[0].vertices();
    // Clipping one corner generates a quadrilateral represented by two fan triangles.
    assert_eq!(vertices.len(), 6);
    let mut saw_lower_intersection = false;
    let mut saw_upper_intersection = false;
    for vertex in vertices {
        let u = vertex.view_position[3];
        let v = vertex.view_normal[3];
        let x = vertex.view_position[0];
        let y = vertex.view_position[1];
        let z = vertex.view_position[2];
        // Independent affine world/view relations recover UVs after homogeneous clipping.
        let expected_u = (x + 4.0) / 4.0;
        let expected_v = (y + 0.8 * expected_u) / 1.6;
        assert!(
            (u - expected_u).abs() < 2e-5,
            "u={u}, expected={expected_u}"
        );
        assert!(
            (v - expected_v).abs() < 2e-5,
            "v={v}, expected={expected_v}"
        );
        assert!((z - (-2.0 - 2.0 * u)).abs() < 2e-5);
        saw_lower_intersection |= (u - 1.0 / 3.0).abs() < 2e-5 && v.abs() < 2e-5;
        saw_upper_intersection |= (u - 1.0 / 3.0).abs() < 2e-5 && (v - 1.0 / 3.0).abs() < 2e-5;
    }
    assert!(saw_lower_intersection && saw_upper_intersection);

    // Compare actual covered fragment UVs against an independent reciprocal-W formula.
    let mut saw_perspective_effect = false;
    let mut sampled = 0;
    for triangle in vertices.chunks_exact(3) {
        let input = std::array::from_fn(|i| RasterVertex3d {
            clip: triangle[i].clip,
            attributes: [triangle[i].view_position[3], triangle[i].view_normal[3]],
        });
        let raster = RasterTriangle3d::new(input, [64, 64], false, false)
            .unwrap()
            .unwrap();
        let screen = input.map(|vertex| {
            let [x, y, _, w] = vertex.clip.map(f64::from);
            [32.0 * (x / w + 1.0), 32.0 * (1.0 - y / w)]
        });
        let cross = |a: [f64; 2], b: [f64; 2], p: [f64; 2]| {
            (a[0] - p[0]) * (b[1] - p[1]) - (a[1] - p[1]) * (b[0] - p[0])
        };
        let area = cross(screen[1], screen[2], screen[0]);
        for y in 0..64 {
            for x in 0..64 {
                let Some(fragment) = raster.sample(x, y) else {
                    continue;
                };
                let point = [f64::from(x) + 0.5, f64::from(y) + 0.5];
                let lambda = [
                    cross(screen[1], screen[2], point) / area,
                    cross(screen[2], screen[0], point) / area,
                    cross(screen[0], screen[1], point) / area,
                ];
                let weights: [f64; 3] =
                    std::array::from_fn(|i| lambda[i] / f64::from(input[i].clip[3]));
                let denominator: f64 = weights.iter().sum();
                for channel in 0..2 {
                    let expected = (0..3)
                        .map(|i| weights[i] * f64::from(input[i].attributes[channel]))
                        .sum::<f64>()
                        / denominator;
                    let affine = (0..3)
                        .map(|i| lambda[i] * f64::from(input[i].attributes[channel]))
                        .sum::<f64>();
                    assert!((f64::from(fragment.attributes[channel]) - expected).abs() < 2e-5);
                    saw_perspective_effect |= (expected - affine).abs() > 1e-3;
                }
                sampled += 1;
            }
        }
    }
    assert!(sampled > 0 && saw_perspective_effect);
}

#[test]
fn invalid_uv_count_and_nonfinite_values_fail_closed() {
    let scene = fixture();
    let state = sample_scene3d(
        &scene,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "uv",
    )
    .unwrap();
    let mut bad = bindings();
    bad.mesh_uvs[0].uv.pop();
    assert!(
        PreparedScene3d::prepare_with_texture_uvs(&state, &bad, PreparationBudget3d::default())
            .is_err()
    );
    let mut bad = bindings();
    bad.mesh_uvs[0].uv[0][0] = f32::NAN;
    assert!(
        PreparedScene3d::prepare_with_texture_uvs(&state, &bad, PreparationBudget3d::default())
            .is_err()
    );
}

#[test]
fn empty_uv_bindings_preserve_untextured_padding_and_digest() {
    let scene = fixture();
    let state = sample_scene3d(
        &scene,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "uv",
    )
    .unwrap();
    let original = PreparedScene3d::prepare(&state, PreparationBudget3d::default()).unwrap();
    let empty = TextureBindings3d {
        normal_maps: vec![],
        mesh_uvs: vec![],
        metallic_roughness: vec![],
        emissive: vec![],
        materials: vec![],
    };
    let prepared =
        PreparedScene3d::prepare_with_texture_uvs(&state, &empty, PreparationBudget3d::default())
            .unwrap();
    let prepared = prepared.test_scene();
    assert_eq!(original.digest(), prepared.digest());
    assert_eq!(
        original.camera_passes()[0].vertices(),
        prepared.camera_passes()[0].vertices()
    );
    for vertex in original.camera_passes()[0].vertices() {
        assert_eq!(vertex.view_position[3].to_bits(), 0);
        assert_eq!(vertex.view_normal[3].to_bits(), 0);
    }
}

#[test]
fn uv_clipping_work_is_charged_beyond_the_untextured_budget() {
    let scene = fixture();
    let state = sample_scene3d(
        &scene,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "uv",
    )
    .unwrap();
    let ordinary = PreparedScene3d::prepare(&state, PreparationBudget3d::default()).unwrap();
    let baseline = ordinary.stats().model_work;
    // The exact untextured allowance cannot pay for UV binding and clipping work.
    let tight = PreparationBudget3d {
        remaining_bytes: 128 * 1024 * 1024,
        remaining_model_work: baseline,
    };
    assert!(PreparedScene3d::prepare_with_texture_uvs(&state, &bindings(), tight).is_err());
    let textured = PreparedScene3d::prepare_with_texture_uvs(
        &state,
        &bindings(),
        PreparationBudget3d::default(),
    )
    .unwrap();
    assert!(textured.test_scene().stats().model_work > baseline);
}
