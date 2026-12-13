//! Contract and rendered behavior for an original data-driven orbital HUD.

use rve_project::style::{self, RecipeDefinition, RecipeRequest};
use rve_render::Renderer;
use rve_scene::Content;
use serde_json::Value;
use std::path::Path;

const DEFINITION: &str = include_str!("../../../presets/recipes/hud-orbital-v1.json");
const REQUESTS: [&str; 2] = [
    include_str!("../../../examples/hud-recipes/orbital-a.request.json"),
    include_str!("../../../examples/hud-recipes/orbital-b.request.json"),
];
const SCENES: [&str; 2] = [
    include_str!("../../../examples/hud-recipes/orbital-a.scene.json"),
    include_str!("../../../examples/hud-recipes/orbital-b.scene.json"),
];

fn compile(request: &Value) -> rve_scene::Scene {
    let definition: RecipeDefinition = serde_json::from_str(DEFINITION).unwrap();
    let request: RecipeRequest = serde_json::from_value(request.clone()).unwrap();
    style::compile(&definition, &request).unwrap().scene
}

#[test]
fn orbital_packs_bind_values_labels_and_bounded_geometry() {
    for (input, stored_scene) in REQUESTS.into_iter().zip(SCENES) {
        let mut request: Value = serde_json::from_str(input).unwrap();
        let scene = compile(&request);
        let published = rve_scene::migrate_to_v35(&scene).unwrap();
        // Compare the published wire bytes, avoiding a second floating-point parse.
        assert_eq!(
            serde_json::to_vec_pretty(&published).unwrap(),
            stored_scene.as_bytes()
        );
        let instance = request["instance_id"].as_str().unwrap();
        let channels = request["content"]["items"]["channels"].as_array().unwrap();
        for channel in channels {
            let id = channel["id"].as_str().unwrap();
            let reading = channel["numbers"]["value"].as_f64().unwrap();
            let label = channel["text"]["reading"].as_str().unwrap();
            // The fixture author supplies numeric text; verify it agrees with the data.
            assert_eq!(label, format!("{}%", (reading * 100.0).round() as u32));
            let expected = format!("r.{instance}.channels.{id}.reading");
            let layer = scene
                .layers
                .iter()
                .find(|layer| layer.id == expected)
                .unwrap();
            let Content::Rect { width, .. } = layer.content else {
                panic!("bar must be a rectangle")
            };
            assert!((width * layer.transform.scale_x - 640.0 * 0.31 * reading).abs() < 1e-8);
            let expected = format!("r.{instance}.channels.{id}.number");
            let layer = scene
                .layers
                .iter()
                .find(|layer| layer.id == expected)
                .unwrap();
            let Content::Text { ref text, .. } = layer.content else {
                panic!("reading must be text")
            };
            assert_eq!(text, label);
        }
        // Out-of-range numeric input is clamped geometrically, not used to format text.
        request["content"]["items"]["channels"][0]["numbers"]["value"] = 1.5.into();
        let clamped = compile(&request);
        let layer = clamped
            .layers
            .iter()
            .find(|layer| layer.id.ends_with("channel-1.reading"))
            .unwrap();
        let Content::Rect { width, .. } = layer.content else {
            panic!("bar must be a rectangle")
        };
        assert!((width * layer.transform.scale_x - 640.0 * 0.31).abs() < 1e-8);
        // Zero and negative readings collapse the bar without invalid zero dimensions.
        for value in [0.0, -0.5] {
            request["content"]["items"]["channels"][0]["numbers"]["value"] = value.into();
            let scene = compile(&request);
            let layer = scene
                .layers
                .iter()
                .find(|layer| layer.id.ends_with("channel-1.reading"))
                .unwrap();
            assert_eq!(layer.transform.scale_x, 0.0);
        }
    }
}

#[test]
fn orbital_glow_contributes_light_and_scan_moves() {
    let request: Value = serde_json::from_str(REQUESTS[0]).unwrap();
    let scene = compile(&request);
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/hud-recipes");
    let mut renderer = Renderer::new(&scene, &root).unwrap();
    let first = renderer.render(&scene, 0).unwrap();
    let last = renderer.render(&scene, 119).unwrap();
    assert_ne!(first.rgba, last.rgba);
    let mut without_glow = scene.clone();
    let globe = without_glow
        .layers
        .iter_mut()
        .find(|layer| layer.id.ends_with(".globe"))
        .unwrap();
    assert!(!globe.effects.is_empty());
    globe.effects.clear();
    let plain = Renderer::new(&without_glow, &root)
        .unwrap()
        .render(&without_glow, 0)
        .unwrap();
    // The glow is additive in this opaque fixture and must affect pixels around the globe.
    let positive = first
        .rgba
        .chunks_exact(4)
        .zip(plain.rgba.chunks_exact(4))
        .filter(|(a, b)| a[..3].iter().zip(&b[..3]).any(|(x, y)| x > y))
        .count();
    assert!(
        positive > 500,
        "expected visible glow, got {positive} pixels"
    );
}
