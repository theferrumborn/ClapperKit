//! Metal tests for bounded compact native/image root resources.

use super::*;
use crate::{Backend, Renderer, RendererInputs};

fn fixture(size: Option<[u32; 2]>) -> (Scene, RendererInputs) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/native3d-uhd-assets-v1");
    let mut json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("scene.json")).unwrap()).unwrap();
    if let Some([width, height]) = size {
        json["width"] = width.into();
        json["height"] = height.into();
        json["layers"][0]["content"]["scene"]["width"] = width.into();
        json["layers"][0]["content"]["scene"]["height"] = height.into();
        // Keep the image visible when the native UHD fixture is reduced for unit tests.
        json["layers"][1]["content"]["width"] = 24.into();
        json["layers"][1]["content"]["height"] = 24.into();
        json["layers"][1]["transform"]["x"] = 5.into();
        json["layers"][1]["transform"]["y"] = 5.into();
    }
    let scene: Scene = serde_json::from_value(json).unwrap();
    scene.validate().unwrap();
    let inputs = RendererInputs::load(&scene, &root).unwrap();
    (scene, inputs)
}

#[test]
fn compact_pool_reuses_and_switches_to_full_before_effects() {
    let (scene, inputs) = fixture(Some([96, 54]));
    let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Gpu).unwrap();
    let first = renderer.render(&scene, 0).unwrap();
    let gpu = renderer.gpu.as_ref().unwrap();
    let compact = gpu.resources.as_ref().unwrap();
    assert!(compact.compact);
    assert_eq!(compact.scratch_a.size(), 16);
    assert_eq!(compact.scratch_b.size(), 16);
    // A future unplanned shader pass must fail before submission, not index the placeholders.
    assert!(
        gpu.dispatch("snapshot_backdrop", &Parameters::new(96, 54))
            .is_err()
    );
    let generation = gpu.resource_generation;
    assert_eq!(renderer.render(&scene, 0).unwrap().rgba, first.rgba);
    assert_eq!(
        renderer.gpu.as_ref().unwrap().resource_generation,
        generation
    );

    let mut with_effect = serde_json::to_value(&scene).unwrap();
    with_effect["layers"][1]["effects"] = serde_json::json!([{"type":"blur","sigma":0.0}]);
    let with_effect: Scene = serde_json::from_value(with_effect).unwrap();
    // A declared zero blur preserves pixels while still requiring the full conservative mode.
    assert_eq!(renderer.render(&with_effect, 0).unwrap().rgba, first.rgba);
    let gpu = renderer.gpu.as_ref().unwrap();
    assert!(!gpu.resources.as_ref().unwrap().compact);
    assert_eq!(
        gpu.resources.as_ref().unwrap().scratch_a.size(),
        96 * 54 * 16
    );
    assert!(gpu.resource_generation > generation);
    assert_eq!(renderer.render(&scene, 0).unwrap().rgba, first.rgba);
    assert!(
        renderer
            .gpu
            .as_ref()
            .unwrap()
            .resources
            .as_ref()
            .unwrap()
            .compact
    );
}

#[test]
fn compact_target_accounting_rejects_one_byte_over_budget() {
    let mut gpu = GpuRenderer::new().unwrap();
    let full = gpu.resource_layout_mode(96, 54, false).unwrap();
    let compact = gpu.resource_layout_mode(96, 54, true).unwrap();
    assert_eq!(full.owned - compact.owned, 2 * (96 * 54 * 16 - 16));
    let asset = gpu.asset_footprint().slots_and_staging();
    let exact = MAX_OWNED_GPU_BYTES - compact.owned - asset;
    // The same existing one-GiB limit applies to compact root allocation.
    gpu.backend_reserved_bytes = exact + 1;
    assert!(gpu.create_resources_mode(96, 54, false, true).is_err());
    gpu.backend_reserved_bytes = exact;
    let allocated = gpu.create_resources_mode(96, 54, false, true).unwrap();
    assert_eq!(allocated.owned_bytes, compact.owned);
    assert_eq!(allocated.scratch_a.size(), 16);
    assert_eq!(allocated.scratch_b.size(), 16);
}

#[test]
fn mask_temporal_and_nested_scenes_use_full_scratch_resources() {
    let (scene, inputs) = fixture(Some([96, 54]));
    let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Gpu).unwrap();
    let original = renderer.render(&scene, 0).unwrap();
    assert!(
        renderer
            .gpu
            .as_ref()
            .unwrap()
            .resources
            .as_ref()
            .unwrap()
            .compact
    );
    let base = serde_json::to_value(&scene).unwrap();
    let mut mask = base.clone();
    mask["layers"][1]["mask"] =
        serde_json::json!({"content":{"type":"rect","width":12,"height":12}});
    let mut temporal = base.clone();
    temporal["output"] = serde_json::json!({"temporal":{"type":"motion_blur","samples":2,"shutter":{"numerator":1,"denominator":1},"boundary":"clamp"}});
    let mut backdrop = base.clone();
    backdrop["layers"][1]["backdrop"] = serde_json::json!({"sigma":1.0,"tint":[0.1,0.2,0.3,0.1]});
    let mut strict = base.clone();
    strict["output"] = serde_json::json!({"pixel_canvas":{"cell_px":[1,1],"palette":{"colors":[[0,0,0,255],[255,255,255,255]]}}});
    // Existing strict-pixel rules reject native 3D, so this cannot reach compact allocation.
    let strict: Scene = serde_json::from_value(strict).unwrap();
    assert!(strict.validate().is_err());
    let mut nested = base;
    nested["layers"][1]["content"] =
        serde_json::json!({"type":"composition","composition":"child"});
    nested["compositions"] = serde_json::json!([{"id":"child","width":24,"height":24,"duration_frames":300,"background":[0,0,0,0],"layers":[]}]);
    for changed in [mask, temporal, backdrop, nested] {
        let changed: Scene = serde_json::from_value(changed).unwrap();
        changed.validate().unwrap();
        renderer.render(&changed, 0).unwrap();
        let resources = renderer.gpu.as_ref().unwrap().resources.as_ref().unwrap();
        assert!(!resources.compact);
        assert_eq!(resources.scratch_a.size(), 96 * 54 * 16);
        assert_eq!(resources.scratch_b.size(), 96 * 54 * 16);
    }
    // Reentering compact mode releases full resources only after queued work completes.
    assert_eq!(renderer.render(&scene, 0).unwrap().rgba, original.rgba);
    assert!(
        renderer
            .gpu
            .as_ref()
            .unwrap()
            .resources
            .as_ref()
            .unwrap()
            .compact
    );
}

#[test]
#[ignore = "allocates and renders several real UHD CPU/Metal targets"]
fn compact_uhd_native_and_image_render_and_reuse() {
    let (scene, inputs) = fixture(None);
    let mut gpu = Renderer::new_with_inputs(&scene, inputs.clone(), Backend::Gpu).unwrap();
    let first = gpu.render(&scene, 0).unwrap();
    assert_eq!(first.rgba.len(), 3840 * 2160 * 4);
    let gpu_resource = gpu.gpu.as_ref().unwrap().resources.as_ref().unwrap();
    assert!(gpu_resource.compact);
    assert_eq!(gpu_resource.scratch_a.size(), 16);
    assert_eq!(gpu_resource.scratch_b.size(), 16);
    let first_hash = blake3::hash(&first.rgba);
    drop(first);
    let second = gpu.render(&scene, 1).unwrap();
    assert_ne!(first_hash, blake3::hash(&second.rgba));
    drop(second);
    let mut no_image = scene.clone();
    no_image.layers.pop();
    let control = gpu.render(&no_image, 0).unwrap();
    assert_ne!(first_hash, blake3::hash(&control.rgba));
    eprintln!(
        "GPU accounted peak: {} bytes",
        gpu.gpu.as_ref().unwrap().peak_owned_bytes()
    );
}
