//! Source-level tests only: these bindings are not yet a renderable scene feature.

use rve_scene::{
    Asset, AssetKind, Content,
    scene3d::{AlphaMode3d, MeshSource3d, Scene3d, Vertex3d},
    texture3d::{
        MAX_TEXTURE_BINDING_BYTES_3D, MAX_TEXTURE_UV_COMPONENT_3D, MaterialTextureBinding3d,
        MeshUvBinding3d, TextureBindings3d,
    },
};
use std::{mem::size_of, sync::Arc};

fn fixture() -> (Scene3d, Vec<Asset>, TextureBindings3d) {
    // Start from the real versioned scene and replace one procedural mesh with indexed geometry.
    let mut root = rve_scene::parse_scene_bytes(include_bytes!(
        "../../../examples/native3d-orbit/scene.json"
    ))
    .unwrap();
    let Content::Scene3d { scene } = &mut root.layers[0].content else {
        panic!("fixture must contain native geometry")
    };
    let vertex = |position| Vertex3d {
        position,
        normal: [0.0, 0.0, 1.0],
        color: [1.0; 4],
    };
    Arc::make_mut(scene).meshes[0].source = MeshSource3d::Indexed {
        vertices: vec![
            vertex([-1.0, -1.0, 0.0]),
            vertex([1.0, -1.0, 0.0]),
            vertex([0.0, 1.0, 0.0]),
        ],
        triangles: vec![[0, 1, 2]],
    };
    let native = Arc::clone(scene);
    let assets = vec![Asset {
        id: "surface".into(),
        path: "surface.png".into(),
        kind: AssetKind::Png,
    }];
    root.assets = assets.clone();
    root.validate().unwrap();
    let bindings = TextureBindings3d {
        mesh_uvs: vec![MeshUvBinding3d {
            mesh: "orb".into(),
            // Values outside [0,1] remain authored until sampler clamping.
            uv: vec![[-1.0, 0.0], [2.0, 0.0], [0.5, 1.0]],
            tangents: vec![],
        }],
        materials: vec![MaterialTextureBinding3d {
            material: "coral".into(),
            asset: "surface".into(),
        }],
        metallic_roughness: vec![],
        emissive: vec![],
        normal_maps: vec![],
    };
    (native.as_ref().clone(), assets, bindings)
}

fn assert_error(bindings: &TextureBindings3d, scene: &Scene3d, assets: &[Asset], field: &str) {
    let error = bindings
        .validate(scene, assets, MAX_TEXTURE_BINDING_BYTES_3D)
        .unwrap_err();
    assert_eq!(error.field, field, "{error}");
}

#[test]
fn indexed_mesh_and_png_bindings_round_trip_without_clamping_uvs() {
    let (scene, assets, bindings) = fixture();
    bindings
        .validate(&scene, &assets, MAX_TEXTURE_BINDING_BYTES_3D)
        .unwrap();
    let json = serde_json::to_vec(&bindings).unwrap();
    let parsed: TextureBindings3d = serde_json::from_slice(&json).unwrap();
    assert_eq!(parsed, bindings);
    assert_eq!(parsed.mesh_uvs[0].uv[0][0], -1.0);
    assert!(
        serde_json::from_str::<TextureBindings3d>(
            r#"{"mesh_uvs":[],"materials":[],"unexpected":true}"#
        )
        .is_err()
    );
}

#[test]
fn skinned_indexed_uvs_follow_the_source_vertex_count() {
    let (mut scene, assets, mut bindings) = fixture();
    // Skinning changes positions, not the authored per-vertex UV indexing.
    scene.meshes[0].source = serde_json::from_value(serde_json::json!({
        "type":"skinned_indexed",
        "vertices":[
            {"position":[0,0,0],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[1,0,0],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[0,1,0],"normal":[0,0,1],"color":[1,1,1,1]}
        ],
        "triangles":[[0,1,2]],
        "skin":{
            "joints":[{"parent":null,
                "transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
                "animations":{"translation":[],"scale":[],"rotation":[]},
                "inverse_bind":[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]}],
            "influences":[
                {"joints":[0,65535,65535,65535],"weights":[1,0,0,0]},
                {"joints":[0,65535,65535,65535],"weights":[1,0,0,0]},
                {"joints":[0,65535,65535,65535],"weights":[1,0,0,0]}
            ]
        }
    }))
    .unwrap();
    bindings
        .validate(&scene, &assets, MAX_TEXTURE_BINDING_BYTES_3D)
        .unwrap();
    bindings.mesh_uvs[0].uv.pop();
    assert_error(&bindings, &scene, &assets, "uv");
}

#[test]
fn rejects_missing_duplicate_and_ambiguous_bindings() {
    let (scene, assets, bindings) = fixture();
    let mut bad = bindings.clone();
    bad.mesh_uvs[0].mesh = "missing".into();
    assert_error(&bad, &scene, &assets, "mesh");
    bad = bindings.clone();
    bad.materials[0].material = "missing".into();
    assert_error(&bad, &scene, &assets, "material");
    bad = bindings.clone();
    bad.materials[0].asset = "missing".into();
    assert_error(&bad, &scene, &assets, "asset");
    bad = bindings.clone();
    bad.mesh_uvs.push(bad.mesh_uvs[0].clone());
    assert_error(&bad, &scene, &assets, "mesh");
    bad = bindings.clone();
    bad.materials.push(bad.materials[0].clone());
    assert_error(&bad, &scene, &assets, "material");

    // Duplicate declarations are rejected even if an unchecked caller supplies them.
    let mut duplicate_scene = scene.clone();
    duplicate_scene
        .meshes
        .push(duplicate_scene.meshes[0].clone());
    assert_error(&bindings, &duplicate_scene, &assets, "mesh");
    duplicate_scene = scene.clone();
    duplicate_scene
        .materials
        .push(duplicate_scene.materials[0].clone());
    assert_error(&bindings, &duplicate_scene, &assets, "material");
    let mut duplicate_assets = assets.clone();
    duplicate_assets.push(duplicate_assets[0].clone());
    assert_error(&bindings, &scene, &duplicate_assets, "asset");
}

#[test]
fn rejects_bad_uvs_procedural_mesh_and_unmapped_textured_objects() {
    let (scene, assets, bindings) = fixture();
    let mut bad = bindings.clone();
    bad.mesh_uvs[0].uv.pop();
    assert_error(&bad, &scene, &assets, "uv");
    for component in [
        f32::NAN,
        f32::INFINITY,
        -f32::INFINITY,
        MAX_TEXTURE_UV_COMPONENT_3D + 0.25,
    ] {
        bad = bindings.clone();
        bad.mesh_uvs[0].uv[0][0] = component;
        assert_error(&bad, &scene, &assets, "uv");
    }
    bad = bindings.clone();
    bad.mesh_uvs[0].uv[0] = [MAX_TEXTURE_UV_COMPONENT_3D, -MAX_TEXTURE_UV_COMPONENT_3D];
    bad.validate(&scene, &assets, MAX_TEXTURE_BINDING_BYTES_3D)
        .unwrap();
    bad = bindings.clone();
    bad.mesh_uvs[0].mesh = "block".into();
    assert_error(&bad, &scene, &assets, "mesh");
    bad = bindings.clone();
    bad.mesh_uvs.clear();
    assert_error(&bad, &scene, &assets, "object");
    let mut shared_material = scene.clone();
    shared_material.objects[1].material = "coral".into();
    assert_error(&bindings, &shared_material, &assets, "object");
}

#[test]
fn requires_png_and_opaque_material_but_allows_shared_png() {
    let (scene, assets, bindings) = fixture();
    let mut wrong_kind = assets.clone();
    wrong_kind[0].kind = AssetKind::Svg;
    assert_error(&bindings, &scene, &wrong_kind, "asset");
    for alpha in [AlphaMode3d::Blend {}, AlphaMode3d::Mask { cutoff: 0.5 }] {
        let mut changed = scene.clone();
        changed
            .materials
            .iter_mut()
            .find(|m| m.id == "coral")
            .unwrap()
            .alpha = alpha;
        assert_error(&bindings, &changed, &assets, "material");
    }
    // Different material IDs may share one captured texture; unrelated objects still need UVs.
    let mut shared = bindings.clone();
    shared.materials.push(MaterialTextureBinding3d {
        material: "cyan".into(),
        asset: "surface".into(),
    });
    assert_error(&shared, &scene, &assets, "object");
    let mut no_second_object = scene.clone();
    no_second_object.objects.pop();
    shared
        .validate(&no_second_object, &assets, MAX_TEXTURE_BINDING_BYTES_3D)
        .unwrap();
}

#[test]
fn budgets_actual_owner_and_vector_and_string_capacities() {
    let (scene, assets, mut bindings) = fixture();
    // Extra reserved capacity is retained even though it does not change serialized data.
    bindings.mesh_uvs.reserve(7);
    bindings.mesh_uvs[0].uv.reserve(64);
    bindings.mesh_uvs[0].mesh.reserve(40);
    bindings.materials.reserve(7);
    bindings.materials[0].material.reserve(40);
    bindings.materials[0].asset.reserve(40);
    let bytes = size_of::<TextureBindings3d>()
        + bindings.mesh_uvs.capacity() * size_of::<MeshUvBinding3d>()
        + bindings.materials.capacity() * size_of::<MaterialTextureBinding3d>()
        + bindings.mesh_uvs[0].mesh.capacity()
        + bindings.mesh_uvs[0].uv.capacity() * size_of::<[f32; 2]>()
        + bindings.materials[0].material.capacity()
        + bindings.materials[0].asset.capacity();
    assert_eq!(
        bindings
            .validate(&scene, &assets, (bytes - 1) as u64)
            .unwrap_err()
            .field,
        "budget"
    );
    // The receipt lets a caller debit multiple bindings from one aggregate budget.
    assert_eq!(
        bindings.validate(&scene, &assets, bytes as u64).unwrap(),
        bytes as u64
    );
}

#[test]
fn packed_maps_are_role_scoped_and_require_pbr_and_uvs() {
    let (mut scene, assets, mut bindings) = fixture();
    bindings
        .metallic_roughness
        .push(bindings.materials[0].clone());
    assert_error(&bindings, &scene, &assets, "material");
    // The same PNG may independently provide color and linear material data.
    scene
        .materials
        .iter_mut()
        .find(|item| item.id == "coral")
        .unwrap()
        .pbr = Some(
        serde_json::from_value(serde_json::json!({"metallic": 0.5, "roughness": 0.5})).unwrap(),
    );
    let with_both = bindings
        .validate(&scene, &assets, MAX_TEXTURE_BINDING_BYTES_3D)
        .unwrap();
    assert_eq!(bindings.all_material_bindings().count(), 2);
    let mut packed_only = bindings.clone();
    packed_only.materials = Vec::new();
    let packed_bytes = packed_only
        .validate(&scene, &assets, MAX_TEXTURE_BINDING_BYTES_3D)
        .unwrap();
    assert!(with_both > packed_bytes);
    packed_only.mesh_uvs.clear();
    assert_error(&packed_only, &scene, &assets, "object");
    let mut duplicate = bindings.clone();
    duplicate
        .metallic_roughness
        .push(duplicate.metallic_roughness[0].clone());
    assert_error(&duplicate, &scene, &assets, "material");
    let mut invalid_asset = bindings.clone();
    invalid_asset.metallic_roughness[0].asset = "missing".into();
    assert_error(&invalid_asset, &scene, &assets, "asset");
    let json = serde_json::to_value(&bindings).unwrap();
    assert_eq!(json["metallic_roughness"][0]["asset"], "surface");
    assert_eq!(
        serde_json::from_value::<TextureBindings3d>(json).unwrap(),
        bindings
    );
}

#[test]
fn emissive_maps_require_pbr_and_uvs_and_are_bounded_per_role() {
    let (mut scene, assets, mut bindings) = fixture();
    bindings.emissive.push(bindings.materials[0].clone());
    assert_error(&bindings, &scene, &assets, "material");
    scene
        .materials
        .iter_mut()
        .find(|material| material.id == "coral")
        .unwrap()
        .pbr = Some(
        serde_json::from_value(serde_json::json!({"metallic": 0.5, "roughness": 0.5})).unwrap(),
    );
    // A single PNG can serve both color roles without merging their bindings.
    let with_both = bindings
        .validate(&scene, &assets, MAX_TEXTURE_BINDING_BYTES_3D)
        .unwrap();
    assert_eq!(bindings.all_material_bindings().count(), 2);
    let mut only_emissive = bindings.clone();
    only_emissive.materials = Vec::new();
    assert!(
        with_both
            > only_emissive
                .validate(&scene, &assets, MAX_TEXTURE_BINDING_BYTES_3D)
                .unwrap()
    );
    only_emissive.mesh_uvs.clear();
    assert_error(&only_emissive, &scene, &assets, "object");
    let mut duplicate = bindings.clone();
    duplicate.emissive.push(duplicate.emissive[0].clone());
    assert_error(&duplicate, &scene, &assets, "material");
    let mut invalid_asset = bindings.clone();
    invalid_asset.emissive[0].asset = "missing".into();
    assert_error(&invalid_asset, &scene, &assets, "asset");

    let mut oversized = bindings.clone();
    oversized.emissive.resize(129, bindings.emissive[0].clone());
    assert_error(&oversized, &scene, &assets, "bindings");
    let bytes = bindings
        .validate(&scene, &assets, MAX_TEXTURE_BINDING_BYTES_3D)
        .unwrap();
    assert_eq!(
        bindings
            .validate(&scene, &assets, bytes - 1)
            .unwrap_err()
            .field,
        "budget"
    );
    let json = serde_json::to_value(&bindings).unwrap();
    assert_eq!(json["emissive"][0]["asset"], "surface");
    assert_eq!(
        serde_json::from_value::<TextureBindings3d>(json).unwrap(),
        bindings
    );
}

#[test]
fn normal_maps_require_complete_valid_tangent_frames_and_charge_memory() {
    let (mut scene, assets, mut bindings) = fixture();
    scene
        .materials
        .iter_mut()
        .find(|m| m.id == "coral")
        .unwrap()
        .pbr =
        Some(serde_json::from_value(serde_json::json!({"metallic":0.5,"roughness":0.5})).unwrap());
    bindings.normal_maps.push(bindings.materials[0].clone());
    assert_error(&bindings, &scene, &assets, "object");
    bindings.mesh_uvs[0].tangents = vec![[1.0, 0.0, 0.0, -1.0]; 3];
    let with_tangents = bindings
        .validate(&scene, &assets, MAX_TEXTURE_BINDING_BYTES_3D)
        .unwrap();
    let mut no_map = bindings.clone();
    no_map.normal_maps.clear();
    no_map.mesh_uvs[0].tangents = Vec::new();
    assert!(
        with_tangents
            > no_map
                .validate(&scene, &assets, MAX_TEXTURE_BINDING_BYTES_3D)
                .unwrap()
    );
    assert_eq!(
        bindings
            .validate(&scene, &assets, with_tangents - 1)
            .unwrap_err()
            .field,
        "budget"
    );
    let mut bad = bindings.clone();
    bad.mesh_uvs[0].tangents.pop();
    assert_error(&bad, &scene, &assets, "tangents");
    for tangent in [
        [0.0, 0.0, 0.0, 1.0],
        [0.0, 0.0, 1.0, 1.0],
        [1.0, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, f32::NAN],
        [f32::INFINITY, 0.0, 0.0, 1.0],
        [1_048_577.0, 0.0, 0.0, 1.0],
    ] {
        bad = bindings.clone();
        bad.mesh_uvs[0].tangents[0] = tangent;
        assert_error(&bad, &scene, &assets, "tangents");
    }
    bad = bindings.clone();
    bad.mesh_uvs[0].tangents[1][3] *= -1.0;
    assert_error(&bad, &scene, &assets, "tangents");
    bad = bindings.clone();
    bad.normal_maps.push(bad.normal_maps[0].clone());
    assert_error(&bad, &scene, &assets, "material");
    bad = bindings.clone();
    bad.normal_maps[0].asset = "missing".into();
    assert_error(&bad, &scene, &assets, "asset");
    let encoded = serde_json::to_vec(&bindings).unwrap();
    assert_eq!(
        serde_json::from_slice::<TextureBindings3d>(&encoded).unwrap(),
        bindings
    );
}

#[test]
fn material_slot_roles_have_bounded_nonoverlapping_ranges() {
    let (_, _, mut bindings) = fixture();
    bindings
        .metallic_roughness
        .push(bindings.materials[0].clone());
    bindings.emissive.push(bindings.materials[0].clone());
    bindings.normal_maps.push(bindings.materials[0].clone());
    assert_eq!(bindings.material_binding_count(), 4);
    assert_eq!(
        (0..5)
            .map(|i| bindings.is_linear_data_slot(i))
            .collect::<Vec<_>>(),
        vec![false, true, false, true, false]
    );
    assert_eq!(
        (0..5)
            .map(|i| bindings.is_emissive_slot(i))
            .collect::<Vec<_>>(),
        vec![false, false, true, false, false]
    );
}
