//! End-to-end internal CPU raster tests; no published scene-format support is implied.

use super::*;
use crate::{
    RendererInputs,
    scene3d::{
        prepare::{PreparationBudget3d, PreparedScene3d},
        texture::BoundOpaqueTexture3d,
    },
};
use rve_core::FrameSample;
use rve_scene::{
    Scene,
    scene3d::{Scene3d, SourceLimits3d},
    scene3d_eval::sample_scene3d,
    texture3d::{MaterialTextureBinding3d, MeshUvBinding3d, TextureBindings3d},
};
use serde_json::json;
use std::sync::Arc;

fn png(width: u32, height: u32, rgba: &[u8]) -> Arc<[u8]> {
    // Encode genuine captured PNG bytes, as production asset loading does.
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(rgba).unwrap();
        writer.finish().unwrap();
    }
    Arc::from(bytes)
}

fn fixture() -> (
    Scene3d,
    Scene,
    TextureBindings3d,
    RendererInputs,
    Vec<BoundOpaqueTexture3d>,
) {
    // A 6x3 orthographic viewport maps each 2x2 world square to exactly 3x3 pixels.
    let native: Scene3d = serde_json::from_value(json!({
        "width":6,"height":3,"clear_rgba":[0,0,0,0],"samples":"center",
        "meshes":[{"id":"quad","source":{"type":"indexed","vertices":[
            {"position":[-1,-1,-4],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[1,-1,-4],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[-1,1,-4],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[1,1,-4],"normal":[0,0,1],"color":[1,1,1,1]}
        ],"triangles":[[0,1,2],[1,3,2]]}}],
        "materials":[
            {"id":"left","base_rgba":[1,1,1,1],"alpha":{"type":"opaque"},
             "diffuse":1,"specular_rgb":[0,0,0],"shininess":1,"cull":"none"},
            {"id":"right","base_rgba":[1,1,1,1],"alpha":{"type":"opaque"},
             "diffuse":1,"specular_rgb":[0,0,0],"shininess":1,"cull":"none"}
        ],
        "objects":[
            {"id":"hidden","mesh":"quad","material":"right",
             "transform":{"translation":[100,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
             "animations":{"translation":[],"scale":[],"rotation":[]},"casts_shadow":false,"receives_shadow":false},
            {"id":"left-object","mesh":"quad","material":"left",
             "transform":{"translation":[-1,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
             "animations":{"translation":[],"scale":[],"rotation":[]},"casts_shadow":false,"receives_shadow":false},
            {"id":"right-object","mesh":"quad","material":"right",
             "transform":{"translation":[1,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
             "animations":{"translation":[],"scale":[],"rotation":[]},"casts_shadow":false,"receives_shadow":false}
        ],
        "camera":{"pose":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1]},
            "animations":{"translation":[],"rotation":[]},
            "projection":{"type":"orthographic","vertical_span":2},"near":1,"far":9},
        "ambient_rgb":[1,1,1],"lights":[]
    })).unwrap();
    let root: Scene = serde_json::from_value(json!({
        "schema_version":2,"name":"texture assets","width":6,"height":3,
        "fps":{"numerator":30,"denominator":1},"duration_frames":1,
        "background":[0,0,0,0],"fonts":[],"layers":[],
        "assets":[{"id":"checker","path":"checker.png","kind":"png"},
                  {"id":"pink","path":"pink.png","kind":"png"}]
    }))
    .unwrap();
    let bindings = TextureBindings3d {
        normal_maps: vec![],
        mesh_uvs: vec![MeshUvBinding3d {
            tangents: vec![],
            mesh: "quad".into(),
            // UV origin is top-left even though native world Y points upward.
            uv: vec![[0.0, 1.0], [1.0, 1.0], [0.0, 0.0], [1.0, 0.0]],
        }],
        // Deliberately reverse draw/material order and reuse identical numeric materials.
        materials: vec![
            MaterialTextureBinding3d {
                material: "right".into(),
                asset: "pink".into(),
            },
            MaterialTextureBinding3d {
                material: "left".into(),
                asset: "checker".into(),
            },
        ],
        metallic_roughness: vec![],
        emissive: vec![],
    };
    bindings
        .validate(&native, &root.assets, 16 * 1024 * 1024)
        .unwrap();
    let mut inputs = RendererInputs::default();
    inputs
        .asset_bytes
        .insert("pink".into(), png(1, 1, &[255, 0, 255, 255]));
    inputs.asset_bytes.insert(
        "checker".into(),
        png(
            2,
            2,
            &[
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
            ],
        ),
    );
    let mut renderer =
        crate::Renderer::new_with_inputs(&root, inputs.clone(), crate::Backend::Cpu).unwrap();
    let textures = bindings
        .materials
        .iter()
        .map(|binding| {
            renderer
                .prepare_bound_native_texture(&root, &binding.asset, u64::MAX, u64::MAX)
                .unwrap()
        })
        .collect();
    (native, root, bindings, inputs, textures)
}

#[test]
fn filtered_cpu_raster_uses_source_footprint_and_rejects_wrong_chains() {
    let (native, root, bindings, mut inputs, _) = fixture();
    let mut rgba = Vec::new();
    for y in 0..64 {
        for x in 0..64 {
            let value = if (x + y) % 2 == 0 { 0 } else { 255 };
            rgba.extend_from_slice(&[value, value, value, 255]);
        }
    }
    inputs
        .asset_bytes
        .insert("checker".into(), png(64, 64, &rgba));
    let mut renderer =
        crate::Renderer::new_with_inputs(&root, inputs.clone(), crate::Backend::Cpu).unwrap();
    let textures: Vec<_> = bindings
        .materials
        .iter()
        .map(|binding| {
            renderer
                .prepare_bound_native_texture(&root, &binding.asset, u64::MAX, u64::MAX)
                .unwrap()
        })
        .collect();
    let chains: Vec<_> = textures
        .iter()
        .map(|texture| {
            let image = texture.texture();
            let [width, height] = image.size();
            MipChain3d::build(width, height, image.linear_rgba(), u64::MAX, u64::MAX).unwrap()
        })
        .collect();
    let chain_views: Vec<_> = chains.iter().collect();
    let state = sample_scene3d(
        &native,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "texture",
    )
    .unwrap();
    let prepared = PreparedScene3d::prepare_with_texture_footprints(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    // An outer frame can reserve the exact filtered sampling work before cache lookup.
    let work = CpuViewport3d::filtered_work(&prepared, &bindings, &textures, &inputs).unwrap();
    let baseline =
        CpuViewport3d::textured_work(prepared.uv(), &bindings, &textures, &inputs).unwrap();
    let scene = prepared.uv().scene();
    let triangles: u64 = scene
        .camera_passes()
        .iter()
        .map(|pass| (pass.vertices().len() / 3) as u64)
        .sum();
    let (sampled_candidates, _) = textured_candidates(prepared.uv()).unwrap();
    assert_eq!(
        work,
        baseline + sampled_candidates * 256 + triangles + textures.len() as u64
    );
    let scan_work =
        CpuViewport3d::filtered_validation_work(&prepared, &bindings, &textures, &inputs).unwrap();
    let draw_work =
        CpuViewport3d::filtered_draw_work(&prepared, &bindings, &textures, &inputs).unwrap();
    assert_eq!(draw_work, work + scan_work);
    // Pre-cache admission must reject stale snapshots and foreign chains, not just budget them.
    assert_eq!(
        CpuViewport3d::validate_filtered_inputs(
            &prepared,
            &bindings,
            &textures,
            &chain_views,
            &inputs,
            scan_work
        )
        .unwrap(),
        scan_work
    );
    let mut stale_inputs = inputs.clone();
    let mut altered = stale_inputs.asset_bytes["checker"].to_vec();
    altered[0] ^= 1;
    stale_inputs
        .asset_bytes
        .insert("checker".into(), Arc::from(altered));
    assert!(matches!(
        CpuViewport3d::validate_filtered_inputs(
            &prepared,
            &bindings,
            &textures,
            &chain_views,
            &stale_inputs,
            scan_work - 1
        ),
        Err(CpuExecutionError3d::Budget)
    ));
    assert!(matches!(
        CpuViewport3d::validate_filtered_inputs(
            &prepared,
            &bindings,
            &textures,
            &chain_views,
            &stale_inputs,
            scan_work
        ),
        Err(CpuExecutionError3d::Input("texture asset identity"))
    ));
    assert!(matches!(
        CpuViewport3d::validate_filtered_inputs(
            &prepared,
            &bindings,
            &textures,
            &[],
            &inputs,
            scan_work
        ),
        Err(CpuExecutionError3d::Input("mip chain count"))
    ));
    let filtered = CpuViewport3d::render_filtered(
        &prepared,
        &bindings,
        &textures,
        &chain_views,
        &inputs,
        u64::MAX,
        draw_work,
    )
    .unwrap();
    let legacy = CpuViewport3d::render_textured(
        prepared.uv(),
        &bindings,
        &textures,
        &inputs,
        u64::MAX,
        u64::MAX,
    )
    .unwrap();
    // A 64-pixel checker minified into three pixels should integrate to linear gray.
    for y in 0..3 {
        for x in 0..3 {
            let pixel = filtered.linear_premultiplied()[y * 6 + x];
            assert!((pixel[0] - 0.5).abs() < 0.001, "{pixel:?}");
        }
    }
    assert_ne!(
        filtered.linear_premultiplied(),
        legacy.linear_premultiplied()
    );
    assert!(matches!(
        CpuViewport3d::render_filtered(
            &prepared,
            &bindings,
            &textures,
            &chain_views,
            &inputs,
            u64::MAX,
            draw_work - 1
        ),
        Err(CpuExecutionError3d::Budget)
    ));
    let wrong: Vec<_> = chains.iter().rev().collect();
    assert!(matches!(
        CpuViewport3d::validate_filtered_inputs(
            &prepared, &bindings, &textures, &wrong, &inputs, scan_work
        ),
        Err(CpuExecutionError3d::Input("mip base identity"))
    ));
    assert!(matches!(
        CpuViewport3d::render_filtered(
            &prepared,
            &bindings,
            &textures,
            &wrong,
            &inputs,
            u64::MAX,
            u64::MAX
        ),
        Err(CpuExecutionError3d::Input("mip base identity"))
    ));
}

#[test]
fn sampling_budget_counts_only_the_draws_with_texture_bindings() {
    let (native, _, mut bindings, inputs, mut textures) = fixture();
    // Both visible quads cover the same area, but only the left one samples a map.
    bindings
        .materials
        .retain(|binding| binding.material == "left");
    let state = sample_scene3d(
        &native,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "texture",
    )
    .unwrap();
    let prepared = PreparedScene3d::prepare_with_texture_uvs(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let (weighted, scan_work) = textured_candidates(&prepared).unwrap();
    let all = prepared.scene().stats().color_candidate_samples;
    assert!(scan_work > 0);
    assert!(weighted > 0 && weighted < all);
    // The retained left binding is the second entry in the fixture's texture list.
    textures.remove(0);
    let work = CpuViewport3d::textured_work(&prepared, &bindings, &textures, &inputs).unwrap();
    assert!(
        CpuViewport3d::render_textured(
            &prepared,
            &bindings,
            &textures,
            &inputs,
            MAX_OWNED_BYTES,
            work,
        )
        .is_ok()
    );
    assert!(matches!(
        CpuViewport3d::render_textured(
            &prepared,
            &bindings,
            &textures,
            &inputs,
            MAX_OWNED_BYTES,
            work - 1,
        ),
        Err(CpuExecutionError3d::Budget)
    ));

    // Restore the second binding and ensure its samples are charged as well.
    bindings.materials.push(MaterialTextureBinding3d {
        material: "right".into(),
        asset: "pink".into(),
    });
    let both = PreparedScene3d::prepare_with_texture_uvs(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let (both_weighted, _) = textured_candidates(&both).unwrap();
    assert_eq!(both_weighted, both.scene().stats().color_candidate_samples);
}

#[test]
fn packed_data_texture_applies_metallic_to_ambient_on_both_cpu_paths() {
    let (mut native, mut root, mut bindings, mut inputs, _) = fixture();
    native.materials[0].pbr = Some(rve_scene::scene3d::PbrMaterial3d {
        normal_scale: 1.0,
        metallic: 0.8,
        roughness: 0.5,
        emissive_rgb: [0.0; 3],
        ..Default::default()
    });
    // The alpha byte is ignored for data textures, including fully transparent pixels.
    root.assets.push(
        serde_json::from_value(json!({
            "id": "packed", "path": "packed.png", "kind": "png"
        }))
        .unwrap(),
    );
    inputs
        .asset_bytes
        .insert("packed".into(), png(1, 1, &[7, 128, 64, 0]));
    bindings.metallic_roughness.push(MaterialTextureBinding3d {
        material: "left".into(),
        asset: "packed".into(),
    });
    let mut renderer =
        crate::Renderer::new_with_inputs(&root, inputs.clone(), crate::Backend::Cpu).unwrap();
    let mut textures: Vec<_> = bindings
        .materials
        .iter()
        .map(|binding| {
            renderer
                .prepare_bound_native_texture(&root, &binding.asset, u64::MAX, u64::MAX)
                .unwrap()
        })
        .collect();
    textures.push(
        renderer
            .prepare_bound_native_data_texture(&root, "packed", u64::MAX, u64::MAX)
            .unwrap(),
    );
    let state = sample_scene3d(
        &native,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "texture",
    )
    .unwrap();
    let prepared = PreparedScene3d::prepare_with_texture_footprints(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let regular = CpuViewport3d::render_textured(
        prepared.uv(),
        &bindings,
        &textures,
        &inputs,
        u64::MAX,
        u64::MAX,
    )
    .unwrap();
    let chains: Vec<_> = textures
        .iter()
        .map(|texture| {
            let image = texture.texture();
            let [width, height] = image.size();
            MipChain3d::build(width, height, image.linear_rgba(), u64::MAX, u64::MAX).unwrap()
        })
        .collect();
    let views: Vec<_> = chains.iter().collect();
    let filtered = CpuViewport3d::render_filtered(
        &prepared,
        &bindings,
        &textures,
        &views,
        &inputs,
        u64::MAX,
        u64::MAX,
    )
    .unwrap();
    // At the checker center the base is linear 0.5, multiplied by 1 − metallic.
    let expected = 0.5 * (1.0 - 0.8 * 64.0 / 255.0);
    let regular_pixel = regular.linear_premultiplied()[7];
    let filtered_pixel = filtered.linear_premultiplied()[7];
    for channel in 0..3 {
        assert!(
            (regular_pixel[channel] - expected).abs() < 0.002,
            "{regular_pixel:?}"
        );
        assert!(
            (filtered_pixel[channel] - expected).abs() < 0.002,
            "{filtered_pixel:?}"
        );
    }

    // An independently authored constant material checks both packed channels
    // under direct light, where roughness affects the specular response.
    native.lights.push(
        serde_json::from_value(json!({
            "id": "key", "rotation_xyzw": [0, 0, 0, 1], "rotation_keys": [],
            "linear_rgb": [1, 1, 1], "intensity": 1, "intensity_keys": [],
            "shadow": {"type": "none"}
        }))
        .unwrap(),
    );
    let mut reference = native.clone();
    let factors = reference.materials[0].pbr.as_mut().unwrap();
    factors.metallic *= 64.0 / 255.0;
    factors.roughness *= 128.0 / 255.0;
    let mut color_only = bindings.clone();
    color_only.metallic_roughness.clear();
    let sampled_state = sample_scene3d(
        &native,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "sampled",
    )
    .unwrap();
    let reference_state = sample_scene3d(
        &reference,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "reference",
    )
    .unwrap();
    let sampled = PreparedScene3d::prepare_with_texture_uvs(
        &sampled_state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let reference = PreparedScene3d::prepare_with_texture_uvs(
        &reference_state,
        &color_only,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let actual =
        CpuViewport3d::render_textured(&sampled, &bindings, &textures, &inputs, u64::MAX, u64::MAX)
            .unwrap();
    let expected = CpuViewport3d::render_textured(
        &reference,
        &color_only,
        &textures[..2],
        &inputs,
        u64::MAX,
        u64::MAX,
    )
    .unwrap();
    assert_eq!(
        actual.linear_premultiplied(),
        expected.linear_premultiplied()
    );
}

#[test]
fn pbr_emissive_is_not_multiplied_by_base_color_texture() {
    let (mut native, _root, bindings, inputs, textures) = fixture();
    native.ambient_rgb = [0.0; 3];
    native.materials[0].base_rgba = [0.0, 0.0, 0.0, 1.0];
    native.materials[0].pbr = Some(rve_scene::scene3d::PbrMaterial3d {
        normal_scale: 1.0,
        metallic: 1.0,
        roughness: 0.5,
        emissive_rgb: [0.25, 0.5, 0.75],
        ..Default::default()
    });
    let state = sample_scene3d(
        &native,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "texture",
    )
    .unwrap();
    let textured = PreparedScene3d::prepare_with_texture_uvs(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let rendered = CpuViewport3d::render_textured(
        &textured,
        &bindings,
        &textures,
        &inputs,
        u64::MAX,
        u64::MAX,
    )
    .unwrap();
    // Distinct source texture corners still emit the same authored linear color.
    for index in [0, 2, 12, 14] {
        assert_eq!(
            rendered.linear_premultiplied()[index],
            [0.25, 0.5, 0.75, 1.0]
        );
    }
}

#[test]
fn emissive_png_uses_srgb_rgb_ignores_alpha_and_keeps_material_roles_independent() {
    let (mut native, mut root, mut bindings, mut inputs, _) = fixture();
    native.ambient_rgb = [0.0; 3];
    native.materials[0].base_rgba = [0.0, 0.0, 0.0, 1.0];
    native.materials[0].pbr = Some(rve_scene::scene3d::PbrMaterial3d {
        normal_scale: 1.0,
        metallic: 0.8,
        roughness: 0.5,
        emissive_rgb: [0.5, 0.25, 0.75],
        ..Default::default()
    });
    root.assets.extend([
        serde_json::from_value(json!({"id":"packed","path":"packed.png","kind":"png"})).unwrap(),
        serde_json::from_value(json!({"id":"emission","path":"emission.png","kind":"png"}))
            .unwrap(),
    ]);
    // Transparent emissive and packed pixels retain RGB independently of opacity.
    inputs
        .asset_bytes
        .insert("packed".into(), png(1, 1, &[0, 32, 64, 0]));
    inputs
        .asset_bytes
        .insert("emission".into(), png(1, 1, &[128, 64, 255, 0]));
    bindings.metallic_roughness.push(MaterialTextureBinding3d {
        material: "left".into(),
        asset: "packed".into(),
    });
    bindings.emissive.push(MaterialTextureBinding3d {
        material: "left".into(),
        asset: "emission".into(),
    });
    bindings.validate(&native, &root.assets, u64::MAX).unwrap();
    let mut renderer =
        crate::Renderer::new_with_inputs(&root, inputs.clone(), crate::Backend::Cpu).unwrap();
    let mut textures: Vec<_> = bindings
        .materials
        .iter()
        .map(|binding| {
            renderer
                .prepare_bound_native_texture(&root, &binding.asset, u64::MAX, u64::MAX)
                .unwrap()
        })
        .collect();
    textures.push(
        renderer
            .prepare_bound_native_data_texture(&root, "packed", u64::MAX, u64::MAX)
            .unwrap(),
    );
    textures.push(
        renderer
            .prepare_bound_native_emissive_texture(&root, "emission", u64::MAX, u64::MAX)
            .unwrap(),
    );
    let chains: Vec<_> = textures
        .iter()
        .map(|texture| {
            let image = texture.texture();
            let [width, height] = image.size();
            MipChain3d::build(width, height, image.linear_rgba(), u64::MAX, u64::MAX).unwrap()
        })
        .collect();
    let chain_views: Vec<_> = chains.iter().collect();
    let state = sample_scene3d(
        &native,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "emissive",
    )
    .unwrap();
    let prepared = PreparedScene3d::prepare_with_texture_footprints(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let regular = CpuViewport3d::render_textured(
        prepared.uv(),
        &bindings,
        &textures,
        &inputs,
        u64::MAX,
        u64::MAX,
    )
    .unwrap();
    let filtered = CpuViewport3d::render_filtered(
        &prepared,
        &bindings,
        &textures,
        &chain_views,
        &inputs,
        u64::MAX,
        u64::MAX,
    )
    .unwrap();
    // Compute the expected output independently from the encoded source values.
    let decode = |byte: u8| {
        let encoded = f32::from(byte) / 255.0;
        if encoded <= 0.04045 {
            encoded / 12.92
        } else {
            ((encoded + 0.055) / 1.055).powf(2.4)
        }
    };
    let expected = [
        half::f16::from_f32(decode(128) * 0.5).to_f32(),
        half::f16::from_f32(decode(64) * 0.25).to_f32(),
        0.75,
        1.0,
    ];
    assert_eq!(regular.linear_premultiplied()[7], expected);
    assert_eq!(filtered.linear_premultiplied()[7], expected);
    assert_eq!(
        regular.linear_premultiplied(),
        filtered.linear_premultiplied()
    );

    // A material can emit even when it has no base-color or packed-data map.
    let mut emission_only = bindings.clone();
    emission_only
        .materials
        .retain(|binding| binding.material != "left");
    emission_only.metallic_roughness.clear();
    let emission_only_prepared = PreparedScene3d::prepare_with_texture_uvs(
        &state,
        &emission_only,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let emission_only_textures = vec![textures[0].clone(), textures[3].clone()];
    let emission_only_result = CpuViewport3d::render_textured(
        &emission_only_prepared,
        &emission_only,
        &emission_only_textures,
        &inputs,
        u64::MAX,
        u64::MAX,
    )
    .unwrap();
    assert_eq!(emission_only_result.linear_premultiplied()[7], expected);

    // The emission map uses its own dimensions when selecting a mip level.
    let mut checker = Vec::new();
    for y in 0..8 {
        for x in 0..8 {
            let value = if (x + y) % 2 == 0 { 0 } else { 255 };
            checker.extend_from_slice(&[value, value, value, 0]);
        }
    }
    let mut minified_inputs = inputs.clone();
    minified_inputs
        .asset_bytes
        .insert("emission".into(), png(8, 8, &checker));
    let mut minified_renderer =
        crate::Renderer::new_with_inputs(&root, minified_inputs.clone(), crate::Backend::Cpu)
            .unwrap();
    let mut minified_textures = textures.clone();
    minified_textures[3] = minified_renderer
        .prepare_bound_native_emissive_texture(&root, "emission", u64::MAX, u64::MAX)
        .unwrap();
    let minified_chains: Vec<_> = minified_textures
        .iter()
        .map(|texture| {
            let image = texture.texture();
            let [width, height] = image.size();
            MipChain3d::build(width, height, image.linear_rgba(), u64::MAX, u64::MAX).unwrap()
        })
        .collect();
    let minified_views: Vec<_> = minified_chains.iter().collect();
    let minified = CpuViewport3d::render_filtered(
        &prepared,
        &bindings,
        &minified_textures,
        &minified_views,
        &minified_inputs,
        u64::MAX,
        u64::MAX,
    )
    .unwrap();
    let unfiltered = CpuViewport3d::render_textured(
        prepared.uv(),
        &bindings,
        &minified_textures,
        &minified_inputs,
        u64::MAX,
        u64::MAX,
    )
    .unwrap();
    for pixel in [0, 2, 12, 14] {
        assert_eq!(
            minified.linear_premultiplied()[pixel],
            [0.25, 0.125, 0.375, 1.0]
        );
    }
    assert_ne!(
        minified.linear_premultiplied(),
        unfiltered.linear_premultiplied()
    );

    // A same-source handle decoded for a different role cannot stand in for emissive.
    let mut wrong_role = textures.clone();
    wrong_role[3] = renderer
        .prepare_bound_native_data_texture(&root, "emission", u64::MAX, u64::MAX)
        .unwrap();
    assert!(
        CpuViewport3d::render_textured(
            prepared.uv(),
            &bindings,
            &wrong_role,
            &inputs,
            u64::MAX,
            u64::MAX,
        )
        .is_err()
    );
}

#[test]
fn cpu_renders_actual_linear_png_texels_with_correct_draw_binding() {
    let (native, _root, bindings, inputs, textures) = fixture();
    let state = sample_scene3d(
        &native,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "texture",
    )
    .unwrap();
    let textured = PreparedScene3d::prepare_with_texture_uvs(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let plain = PreparedScene3d::prepare(&state, PreparationBudget3d::default()).unwrap();
    let baseline = CpuViewport3d::render(&plain, u64::MAX).unwrap();
    let actual = CpuViewport3d::render_textured(
        &textured,
        &bindings,
        &textures,
        &inputs,
        u64::MAX,
        u64::MAX,
    )
    .unwrap();
    let pixel = |x: usize, y: usize| actual.linear_premultiplied()[y * 6 + x];
    // Four corner texels and the midpoint distinguish texture orientation and linear bilinear filtering.
    assert_eq!(pixel(0, 0), [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(pixel(2, 0), [0.0, 1.0, 0.0, 1.0]);
    assert_eq!(pixel(0, 2), [0.0, 0.0, 1.0, 1.0]);
    assert_eq!(pixel(2, 2), [1.0, 1.0, 1.0, 1.0]);
    assert_eq!(pixel(1, 1), [0.5, 0.5, 0.5, 1.0]);
    // The first source object was clipped away; remaining draw associations must still match IDs.
    assert_eq!(pixel(4, 1), [1.0, 0.0, 1.0, 1.0]);
    assert_eq!(baseline.linear_premultiplied()[7], [1.0, 1.0, 1.0, 1.0]);
    assert_ne!(
        actual.linear_premultiplied(),
        baseline.linear_premultiplied()
    );
}

#[test]
fn cpu_texturing_rejects_missing_textures_changed_bindings_and_work_exhaustion() {
    let (native, _root, bindings, inputs, textures) = fixture();
    let state = sample_scene3d(
        &native,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "texture",
    )
    .unwrap();
    let prepared = PreparedScene3d::prepare_with_texture_uvs(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    // No candidate pixel may be processed without an adequate work allowance or matching slots.
    assert!(
        CpuViewport3d::render_textured(&prepared, &bindings, &textures, &inputs, u64::MAX, 0)
            .is_err()
    );
    assert!(
        CpuViewport3d::render_textured(
            &prepared,
            &bindings,
            &textures[..1],
            &inputs,
            u64::MAX,
            u64::MAX
        )
        .is_err()
    );
    let mut changed = bindings.clone();
    changed.materials[0].asset = "different".into();
    assert!(
        CpuViewport3d::render_textured(&prepared, &changed, &textures, &inputs, u64::MAX, u64::MAX)
            .is_err()
    );
    // Even valid opaque textures cannot be supplied under each other's asset slots.
    let mut reversed = textures.clone();
    reversed.swap(0, 1);
    assert!(
        CpuViewport3d::render_textured(
            &prepared,
            &bindings,
            &reversed,
            &inputs,
            u64::MAX,
            u64::MAX
        )
        .is_err()
    );
    // A valid asset ID must not accept pixels captured from a different snapshot.
    let mut changed_inputs = inputs.clone();
    changed_inputs
        .asset_bytes
        .insert("pink".into(), png(1, 1, &[0, 255, 255, 255]));
    assert!(
        CpuViewport3d::render_textured(
            &prepared,
            &bindings,
            &textures,
            &changed_inputs,
            u64::MAX,
            u64::MAX
        )
        .is_err()
    );
}

#[test]
fn cpu_bilinear_interpolates_after_srgb_decode() {
    let (native, root, bindings, _, _textures) = fixture();
    let mut inputs = RendererInputs::default();
    inputs
        .asset_bytes
        .insert("pink".into(), png(1, 1, &[255, 0, 255, 255]));
    // A half-gray edge makes averaging in encoded sRGB observably wrong.
    inputs.asset_bytes.insert(
        "checker".into(),
        png(
            2,
            2,
            &[
                0, 0, 0, 255, 128, 128, 128, 255, 0, 0, 0, 255, 128, 128, 128, 255,
            ],
        ),
    );
    let mut renderer =
        crate::Renderer::new_with_inputs(&root, inputs.clone(), crate::Backend::Cpu).unwrap();
    let textures: Vec<_> = bindings
        .materials
        .iter()
        .map(|binding| {
            renderer
                .prepare_bound_native_texture(&root, &binding.asset, u64::MAX, u64::MAX)
                .unwrap()
        })
        .collect();
    let state = sample_scene3d(
        &native,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "linear",
    )
    .unwrap();
    let prepared = PreparedScene3d::prepare_with_texture_uvs(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let result = CpuViewport3d::render_textured(
        &prepared,
        &bindings,
        &textures,
        &inputs,
        u64::MAX,
        u64::MAX,
    )
    .unwrap();
    let encoded = 128.0_f64 / 255.0;
    let decoded = ((encoded + 0.055) / 1.055).powf(2.4);
    let expected = half::f16::from_f32((decoded * 0.5) as f32).to_f32();
    assert_eq!(
        result.linear_premultiplied()[7],
        [expected, expected, expected, 1.0]
    );
}

#[test]
fn textured_entry_with_no_bindings_matches_all_untextured_pixels() {
    let (native, _, _, inputs, _) = fixture();
    let bindings = TextureBindings3d {
        normal_maps: vec![],
        mesh_uvs: vec![],
        materials: vec![],
        metallic_roughness: vec![],
        emissive: vec![],
    };
    let state = sample_scene3d(
        &native,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "empty",
    )
    .unwrap();
    let plain = PreparedScene3d::prepare(&state, PreparationBudget3d::default()).unwrap();
    let uv = PreparedScene3d::prepare_with_texture_uvs(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    // The extra channels must not perturb any existing shading or coverage result.
    let ordinary = CpuViewport3d::render(&plain, u64::MAX).unwrap();
    let textured =
        CpuViewport3d::render_textured(&uv, &bindings, &[], &inputs, u64::MAX, u64::MAX).unwrap();
    assert_eq!(
        ordinary.linear_premultiplied(),
        textured.linear_premultiplied()
    );
}

#[test]
fn fixed_four_passes_keep_draw_texture_mapping_and_are_deterministic() {
    let (mut native, _, bindings, inputs, textures) = fixture();
    native.samples = rve_scene::scene3d::SpatialSamples3d::Fixed4;
    let state = sample_scene3d(
        &native,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "fixed4",
    )
    .unwrap();
    let prepared = PreparedScene3d::prepare_with_texture_uvs(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    // All four independently clipped passes must preserve the same texture bindings.
    assert_eq!(prepared.scene().camera_passes().len(), 4);
    let first = CpuViewport3d::render_textured(
        &prepared,
        &bindings,
        &textures,
        &inputs,
        u64::MAX,
        u64::MAX,
    )
    .unwrap();
    let second = CpuViewport3d::render_textured(
        &prepared,
        &bindings,
        &textures,
        &inputs,
        u64::MAX,
        u64::MAX,
    )
    .unwrap();
    assert_eq!(first.linear_premultiplied(), second.linear_premultiplied());
    assert_eq!(first.linear_premultiplied()[10], [1.0, 0.0, 1.0, 1.0]);
}

#[test]
fn normal_texture_aov_matches_independent_tangent_frame() {
    let (mut native, mut root, mut bindings, mut inputs, mut textures) = fixture();
    native.materials[0].pbr = Some(rve_scene::scene3d::PbrMaterial3d {
        metallic: 0.0,
        roughness: 1.0,
        emissive_rgb: [0.0; 3],
        normal_scale: 0.5,
        ..Default::default()
    });
    root.assets.push(
        serde_json::from_value(json!({
            "id":"normal", "path":"normal.png", "kind":"png"
        }))
        .unwrap(),
    );
    bindings.mesh_uvs[0].tangents = vec![[1.0, 0.0, 0.0, -1.0]; 4];
    bindings.normal_maps.push(MaterialTextureBinding3d {
        material: "left".into(),
        asset: "normal".into(),
    });
    // The normal map is numeric RGB even with a transparent alpha channel.
    inputs
        .asset_bytes
        .insert("normal".into(), png(1, 1, &[220, 175, 235, 0]));
    let mut renderer =
        crate::Renderer::new_with_inputs(&root, inputs.clone(), crate::Backend::Cpu).unwrap();
    textures.push(
        renderer
            .prepare_bound_native_data_texture(&root, "normal", u64::MAX, u64::MAX)
            .unwrap(),
    );
    let state = sample_scene3d(
        &native,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "normal",
    )
    .unwrap();
    let prepared = PreparedScene3d::prepare_with_texture_footprints(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let aov = CpuViewport3d::render_textured_depth(
        prepared.uv(),
        &bindings,
        &textures,
        &inputs,
        u64::MAX,
        u64::MAX,
        DepthOutputs3d {
            object_ids: true,
            view_normals: true,
            ..Default::default()
        },
    )
    .unwrap();
    let normal = aov.view_normals().unwrap()[7];
    let expected = [
        (220.0_f32 / 255.0 * 2.0 - 1.0) * 0.5,
        -(175.0_f32 / 255.0 * 2.0 - 1.0) * 0.5,
        235.0_f32 / 255.0 * 2.0 - 1.0,
    ];
    let length = expected.iter().map(|v| v * v).sum::<f32>().sqrt();
    for (actual, expected) in normal.iter().zip(expected) {
        assert!((actual - expected / length).abs() < 1.0e-5, "{normal:?}");
    }
    assert_eq!(aov.object_ids().unwrap()[7], 2);
    // The untextured-normal material in the same pass keeps its geometric normal.
    assert_eq!(aov.view_normals().unwrap()[10], [0.0, 0.0, 1.0]);

    #[cfg(feature = "experimental-native3d-mip-cpu")]
    {
        let chains: Vec<_> = textures
            .iter()
            .map(|texture| {
                let image = texture.texture();
                let [width, height] = image.size();
                MipChain3d::build(width, height, image.linear_rgba(), u64::MAX, u64::MAX).unwrap()
            })
            .collect();
        let views: Vec<_> = chains.iter().collect();
        let filtered = CpuViewport3d::render_filtered_depth(
            &prepared,
            &bindings,
            &textures,
            &views,
            &inputs,
            crate::scene3d::prepare::PreparationBudget3d {
                remaining_bytes: u64::MAX,
                remaining_model_work: u64::MAX,
            },
            DepthOutputs3d {
                object_ids: true,
                view_normals: true,
                ..Default::default()
            },
        )
        .unwrap();
        for (actual, expected) in filtered.view_normals().unwrap()[7].iter().zip(normal) {
            assert!((actual - expected).abs() < 1.0e-5);
        }
    }
}

#[test]
fn normal_map_work_charges_only_the_draw_that_interpolates_tangents() {
    let (mut native, _, mut bindings, _, _) = fixture();
    native.materials[0].pbr = Some(rve_scene::scene3d::PbrMaterial3d {
        normal_scale: 1.0,
        metallic: 0.0,
        roughness: 1.0,
        emissive_rgb: [0.0; 3],
        ..Default::default()
    });
    let state = sample_scene3d(
        &native,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "texture",
    )
    .unwrap();
    let baseline = PreparedScene3d::prepare_with_texture_uvs(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let (baseline_weight, baseline_scan) = textured_candidates(&baseline).unwrap();
    let mut left_only = bindings.clone();
    left_only
        .materials
        .retain(|binding| binding.material == "left");
    let left = PreparedScene3d::prepare_with_texture_uvs(
        &state,
        &left_only,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let (left_weight, _) = textured_candidates(&left).unwrap();
    bindings.mesh_uvs[0].tangents = vec![[1.0, 0.0, 0.0, 1.0]; 4];
    bindings.normal_maps.push(MaterialTextureBinding3d {
        material: "left".into(),
        asset: "normal".into(),
    });
    let mapped = PreparedScene3d::prepare_with_texture_uvs(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let (mapped_weight, mapped_scan) = textured_candidates(&mapped).unwrap();
    assert_eq!(mapped_weight, baseline_weight + 4 * left_weight);
    let normal_vertices: u64 = mapped
        .scene()
        .camera_passes()
        .iter()
        .enumerate()
        .map(|(i, pass)| {
            pass.draws()
                .iter()
                .zip(mapped.draw_bindings(i).unwrap())
                .filter(|(_, binding)| binding.is_some_and(|b| mapped.texture_roles(b).3.is_some()))
                .map(|(draw, _)| u64::from(draw.vertex_count))
                .sum::<u64>()
        })
        .sum();
    assert_eq!(mapped_scan, baseline_scan + 4 * normal_vertices);
}

#[test]
fn environment_specular_work_is_included_in_textured_geometry_budget() {
    let (mut native, _, bindings, _, _) = fixture();
    native.environment_asset = Some("environment".into());
    native.materials[0].pbr = Some(rve_scene::scene3d::PbrMaterial3d {
        metallic: 0.5,
        roughness: 0.5,
        emissive_rgb: [0.0; 3],
        normal_scale: 1.0,
        ..Default::default()
    });
    let state = sample_scene3d(
        &native,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "texture",
    )
    .unwrap();
    let plan = PreparedScene3d::prepare_with_texture_uvs(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let stats = plan.scene().stats();
    assert!(stats.specular_environment_candidate_samples > 0);
    let exact = PreparationBudget3d {
        remaining_model_work: stats.model_work,
        ..PreparationBudget3d::default()
    };
    // Texture ownership and later render-cache hits reuse this same geometry admission.
    assert!(PreparedScene3d::prepare_with_texture_uvs(&state, &bindings, exact).is_ok());
    assert!(
        PreparedScene3d::prepare_with_texture_uvs(
            &state,
            &bindings,
            PreparationBudget3d {
                remaining_model_work: stats.model_work - 1,
                ..exact
            },
        )
        .is_err()
    );
}
