//! Project publication validates all native texture roles against captured bytes.
use rve_render::RendererInputs;
use rve_scene::Scene;
use serde_json::{Value, json};
use std::sync::Arc;

// RGB is nonzero even though alpha is zero.
const TRANSPARENT_PNG: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0,
    0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 80, 112, 104, 96, 0, 0, 2,
    69, 0, 225, 200, 185, 57, 143, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

fn fixture(role: &str, base: bool, source: &[u8]) -> (Scene, RendererInputs) {
    let mut document: Value = serde_json::from_str(include_str!(
        "../../../examples/handoff-visual/native3d-materials/scene.json"
    ))
    .unwrap();
    let bindings = &mut document["layers"][0]["content"]["textures"];
    bindings["materials"] = if base {
        json!([{"material":"surface", "asset":"pattern"}])
    } else {
        json!([])
    };
    bindings[role] = json!([{"material":"surface", "asset":"pattern"}]);
    if role == "normal_maps" {
        // This planar receiver carries a signed +X tangent for every UV.
        for mesh in bindings["mesh_uvs"].as_array_mut().unwrap() {
            let count = mesh["uv"].as_array().unwrap().len();
            mesh["tangents"] = json!(vec![[1.0, 0.0, 0.0, 1.0]; count]);
        }
    }
    // Current native scenes use the version-aware entry point used by project files.
    let scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(&document).unwrap()).unwrap();
    let mut inputs = RendererInputs::default();
    inputs
        .asset_bytes
        .insert("pattern".into(), Arc::from(source));
    (scene, inputs)
}

#[test]
fn malformed_png_is_rejected_for_each_non_color_role() {
    for role in ["metallic_roughness", "emissive", "normal_maps"] {
        let (scene, inputs) = fixture(role, false, b"not a PNG");
        let error = rve_project::validate_native_texture_inputs(&scene, &inputs).unwrap_err();
        assert!(
            error.to_string().contains("native texture pattern"),
            "{error}"
        );
    }
}

#[test]
fn alpha_is_ignored_for_data_roles_and_enforced_for_shared_base_color() {
    for role in ["metallic_roughness", "emissive", "normal_maps"] {
        let (scene, inputs) = fixture(role, false, TRANSPARENT_PNG);
        rve_project::validate_native_texture_inputs(&scene, &inputs).unwrap();
        let (shared, inputs) = fixture(role, true, TRANSPARENT_PNG);
        let error = rve_project::validate_native_texture_inputs(&shared, &inputs).unwrap_err();
        assert!(error.to_string().contains("opaque"), "{error}");
    }
}

#[test]
fn opaque_png_shared_across_all_roles_is_admitted() {
    let opaque = include_bytes!("../../../examples/handoff-visual/native3d-materials/pattern.png");
    let (mut scene, inputs) = fixture("normal_maps", true, opaque);
    let rve_scene::Content::Scene3dTextured { textures, .. } = &mut scene.layers[0].content else {
        panic!("fixture must be a textured 3D layer");
    };
    let textures = Arc::make_mut(textures);
    textures.metallic_roughness = textures.normal_maps.clone();
    textures.emissive = textures.normal_maps.clone();
    rve_project::validate_native_texture_inputs(&scene, &inputs).unwrap();
}
