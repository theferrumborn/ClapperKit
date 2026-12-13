//! Internal owner tests use real PNG decoding and a captured snapshot.
use super::*;
use crate::{Backend, RendererInputs};
use rve_core::FrameSample;
use rve_scene::{
    scene3d::{Scene3d, SourceLimits3d},
    scene3d_eval::sample_scene3d,
    texture3d::{MaterialTextureBinding3d, MeshUvBinding3d},
};
use serde_json::json;
use std::sync::Arc;

fn png(color: [u8; 4]) -> Arc<[u8]> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&color).unwrap();
        writer.finish().unwrap();
    }
    Arc::from(bytes)
}

pub(in crate::scene3d) fn fixture() -> (Scene3d, Scene, TextureBindings3d, RendererInputs) {
    // Two material slots deliberately reuse one captured PNG and decoded pixel owner.
    let native = serde_json::from_value(json!({
        "width":8,"height":8,"clear_rgba":[0,0,0,0],"samples":"center",
        "meshes":[{"id":"triangle","source":{"type":"indexed","vertices":[
            {"position":[-1,-1,-4],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[1,-1,-4],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[0,1,-4],"normal":[0,0,1],"color":[1,1,1,1]}
        ],"triangles":[[0,1,2]]}}],
        "materials":[
            {"id":"a","base_rgba":[1,1,1,1],"alpha":{"type":"opaque"},"diffuse":1,"specular_rgb":[0,0,0],"shininess":1,"cull":"none"},
            {"id":"b","base_rgba":[1,1,1,1],"alpha":{"type":"opaque"},"diffuse":1,"specular_rgb":[0,0,0],"shininess":1,"cull":"none"}],
        "objects":[{"id":"one","mesh":"triangle","material":"a",
            "transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
            "animations":{"translation":[],"scale":[],"rotation":[]},"casts_shadow":false,"receives_shadow":false},
            {"id":"two","mesh":"triangle","material":"b",
            "transform":{"translation":[0,0,-1],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
            "animations":{"translation":[],"scale":[],"rotation":[]},"casts_shadow":false,"receives_shadow":false}],
        "camera":{"pose":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1]},
            "animations":{"translation":[],"rotation":[]},"projection":{"type":"orthographic","vertical_span":4},"near":1,"far":9},
        "ambient_rgb":[1,1,1],"lights":[]
    })).unwrap();
    let root: Scene = serde_json::from_value(json!({
        "schema_version":2,"name":"prepared texture owner","width":8,"height":8,
        "fps":{"numerator":30,"denominator":1},"duration_frames":1,
        "background":[0,0,0,0],"fonts":[],"layers":[],
        "assets":[{"id":"image","path":"image.png","kind":"png"}]
    }))
    .unwrap();
    let bindings = TextureBindings3d {
        normal_maps: vec![],
        mesh_uvs: vec![MeshUvBinding3d {
            tangents: vec![],
            mesh: "triangle".into(),
            uv: vec![[0., 0.], [1., 0.], [0.5, 1.]],
        }],
        metallic_roughness: vec![],
        emissive: vec![],
        materials: vec![
            MaterialTextureBinding3d {
                material: "a".into(),
                asset: "image".into(),
            },
            MaterialTextureBinding3d {
                material: "b".into(),
                asset: "image".into(),
            },
        ],
    };
    let mut inputs = RendererInputs::default();
    inputs
        .asset_bytes
        .insert("image".into(), png([255, 0, 0, 255]));
    (native, root, bindings, inputs)
}

#[test]
fn filtered_owner_preserves_snapshots_and_separates_geometry_identity() {
    let (native, root, bindings, inputs) = fixture();
    let state = sample_scene3d(
        &native,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "filtered owner",
    )
    .unwrap();
    let mut renderer = Renderer::new_with_inputs(&root, inputs.clone(), Backend::Cpu).unwrap();
    let legacy = PreparedTextureOwner3d::prepare(
        &mut renderer,
        &root,
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let filtered = PreparedTextureOwner3d::prepare_filtered(
        &mut renderer,
        &root,
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let footprint = filtered.footprint_geometry();
    assert_eq!(
        footprint.uv().scene().digest(),
        legacy.geometry().scene().digest()
    );
    assert_ne!(filtered.digest(), legacy.digest());
    assert_eq!(filtered.textures().len(), 2);
    assert_eq!(
        filtered.textures()[0].texture().linear_rgba().as_ptr(),
        filtered.textures()[1].texture().linear_rgba().as_ptr()
    );
    assert!(
        filtered
            .validate_snapshot(&bindings, &inputs, u64::MAX)
            .is_ok()
    );
    let mut changed = inputs.clone();
    changed
        .asset_bytes
        .insert("image".into(), png([0, 0, 255, 255]));
    assert!(
        filtered
            .validate_snapshot(&bindings, &changed, u64::MAX)
            .is_err()
    );
    let exact = PreparationBudget3d {
        remaining_bytes: filtered.peak_bytes(),
        remaining_model_work: filtered.model_work(),
    };
    let repeat =
        PreparedTextureOwner3d::prepare_filtered(&mut renderer, &root, &state, &bindings, exact)
            .unwrap();
    assert_eq!(repeat.digest(), filtered.digest());
    assert!(
        PreparedTextureOwner3d::prepare_filtered(
            &mut renderer,
            &root,
            &state,
            &bindings,
            PreparationBudget3d {
                remaining_bytes: exact.remaining_bytes - 1,
                ..exact
            }
        )
        .is_err()
    );
    assert!(
        PreparedTextureOwner3d::prepare_filtered(
            &mut renderer,
            &root,
            &state,
            &bindings,
            PreparationBudget3d {
                remaining_model_work: exact.remaining_model_work - 1,
                ..exact
            }
        )
        .is_err()
    );
}

#[test]
fn emissive_png_keeps_straight_srgb_under_zero_alpha() {
    let (mut native, root, mut bindings, mut inputs) = fixture();
    native.materials[0].pbr = Some(rve_scene::scene3d::PbrMaterial3d {
        normal_scale: 1.0,
        metallic: 1.0,
        roughness: 1.0,
        emissive_rgb: [1.0; 3],
        ..Default::default()
    });
    bindings.materials.clear();
    bindings.emissive.push(MaterialTextureBinding3d {
        material: "a".into(),
        asset: "image".into(),
    });
    inputs
        .asset_bytes
        .insert("image".into(), png([128, 64, 32, 0]));
    let state = sample_scene3d(
        &native,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "emissive",
    )
    .unwrap();
    let mut renderer = Renderer::new_with_inputs(&root, inputs.clone(), Backend::Cpu).unwrap();
    let owner = PreparedTextureOwner3d::prepare(
        &mut renderer,
        &root,
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let texture = &owner.textures()[0];
    assert!(texture.is_emissive_texture());
    assert!(!texture.is_data_texture());
    assert_eq!(
        texture.texture().linear_rgba()[0],
        [
            crate::srgb_to_linear(128.0 / 255.0),
            crate::srgb_to_linear(64.0 / 255.0),
            crate::srgb_to_linear(32.0 / 255.0),
            1.0,
        ]
    );
    assert!(
        owner
            .validate_snapshot(&bindings, &inputs, u64::MAX)
            .is_ok()
    );
}

#[test]
fn same_png_keeps_separate_linear_data_and_color_handles() {
    let (mut native, root, mut bindings, mut inputs) = fixture();
    native.materials[0].pbr = Some(rve_scene::scene3d::PbrMaterial3d {
        normal_scale: 1.0,
        metallic: 1.0,
        roughness: 1.0,
        emissive_rgb: [0.0; 3],
        ..Default::default()
    });
    inputs
        .asset_bytes
        .insert("image".into(), png([128, 64, 32, 255]));
    bindings.metallic_roughness.push(MaterialTextureBinding3d {
        material: "a".into(),
        asset: "image".into(),
    });
    bindings.emissive.push(MaterialTextureBinding3d {
        material: "a".into(),
        asset: "image".into(),
    });
    bindings.normal_maps = bindings.metallic_roughness.clone();
    bindings.mesh_uvs[0].tangents = vec![[1.0, 0.0, 0.0, 1.0]; 3];
    let state = sample_scene3d(
        &native,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "data owner",
    )
    .unwrap();
    let mut renderer = Renderer::new_with_inputs(&root, inputs.clone(), Backend::Cpu).unwrap();
    let mut owner = PreparedTextureOwner3d::prepare_filtered(
        &mut renderer,
        &root,
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    assert_eq!(owner.textures().len(), 5);
    let normal = &owner.textures()[4];
    assert!(normal.is_data_texture());
    assert!(std::ptr::eq(
        normal.texture().linear_rgba().as_ptr(),
        owner.textures()[2].texture().linear_rgba().as_ptr()
    ));
    let color = &owner.textures()[0];
    let data = &owner.textures()[2];
    let emissive = &owner.textures()[3];
    assert!(emissive.is_emissive_texture());
    assert_ne!(
        emissive.texture().linear_rgba().as_ptr(),
        color.texture().linear_rgba().as_ptr()
    );
    assert_eq!(
        emissive.texture().linear_rgba(),
        color.texture().linear_rgba()
    );
    assert!(!color.is_data_texture());
    assert!(data.is_data_texture());
    assert!((data.texture().linear_rgba()[0][1] - 64.0 / 255.0).abs() < 1e-6);
    assert!(color.texture().linear_rgba()[0][1] < data.texture().linear_rgba()[0][1]);
    assert!(
        owner
            .validate_snapshot(&bindings, &inputs, u64::MAX)
            .is_ok()
    );
    // The same asset ID and hash must not let color and data roles be exchanged.
    owner.textures.swap(0, 2);
    assert!(
        owner
            .validate_snapshot(&bindings, &inputs, u64::MAX)
            .is_err()
    );
    owner.textures.swap(0, 2);
    let set = crate::scene3d::mip_set::MipChainSet3d::build(owner.textures(), u64::MAX, u64::MAX)
        .unwrap();
    // Emissive has a separate decoded owner because it ignores the source alpha.
    assert_eq!(set.unique_count(), 3);
    set.with_chains(u64::MAX, |chains| {
        assert!(std::ptr::eq(chains[0], chains[1]));
        assert!(!std::ptr::eq(chains[0], chains[2]));
        assert!(!std::ptr::eq(chains[0], chains[3]));
        assert!(!std::ptr::eq(chains[2], chains[3]));
        // Two linear-data bindings for one PNG share an immutable mip pyramid.
        assert!(std::ptr::eq(chains[2], chains[4]));
    })
    .unwrap();
}

#[test]
fn owner_binds_snapshot_identity_and_enforces_actual_receipts() {
    let (native, root, bindings, inputs) = fixture();
    let state = sample_scene3d(
        &native,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "owner fixture",
    )
    .unwrap();
    let mut renderer = Renderer::new_with_inputs(&root, inputs.clone(), Backend::Cpu).unwrap();
    let owner = PreparedTextureOwner3d::prepare(
        &mut renderer,
        &root,
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    assert_eq!(owner.textures().len(), 2);
    assert_eq!(
        owner.textures()[0].texture().linear_rgba().as_ptr(),
        owner.textures()[1].texture().linear_rgba().as_ptr()
    );
    let snapshot_work = owner
        .validate_snapshot(&bindings, &inputs, u64::MAX)
        .unwrap();
    assert!(
        owner
            .validate_snapshot(&bindings, &inputs, snapshot_work - 1)
            .is_err()
    );
    assert!(
        owner
            .validate_snapshot(&bindings, &inputs, snapshot_work)
            .is_ok()
    );
    let mut changed = inputs.clone();
    changed
        .asset_bytes
        .insert("image".into(), png([0, 0, 255, 255]));
    assert!(
        owner
            .validate_snapshot(&bindings, &changed, u64::MAX)
            .is_err()
    );
    let mut reordered = bindings.clone();
    reordered.materials.reverse();
    assert!(
        owner
            .validate_snapshot(&reordered, &inputs, u64::MAX)
            .is_err()
    );
    let exact = PreparationBudget3d {
        remaining_bytes: owner.peak_bytes(),
        remaining_model_work: owner.model_work(),
    };
    let second =
        PreparedTextureOwner3d::prepare(&mut renderer, &root, &state, &bindings, exact).unwrap();
    assert_eq!(owner.digest(), second.digest());
    assert_eq!(owner.retained_bytes(), second.retained_bytes());
    assert!(
        PreparedTextureOwner3d::prepare(
            &mut renderer,
            &root,
            &state,
            &bindings,
            PreparationBudget3d {
                remaining_bytes: exact.remaining_bytes - 1,
                ..exact
            }
        )
        .is_err()
    );
    assert!(
        PreparedTextureOwner3d::prepare(
            &mut renderer,
            &root,
            &state,
            &bindings,
            PreparationBudget3d {
                remaining_model_work: exact.remaining_model_work - 1,
                ..exact
            }
        )
        .is_err()
    );
    let mut changed_renderer = Renderer::new_with_inputs(&root, changed, Backend::Cpu).unwrap();
    let other = PreparedTextureOwner3d::prepare(
        &mut changed_renderer,
        &root,
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    assert_ne!(owner.digest(), other.digest());
}
