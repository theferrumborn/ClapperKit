//! Compiler and rendered held-pivot checks for the reusable paper cutout recipe.

use rve_project::style::{self, RecipeDefinition, RecipeRequest};
use rve_render::Renderer;
use rve_scene::{Content, Property, Scene};
use serde_json::Value;
use std::path::Path;

const DEFINITION: &str = include_str!("../../../presets/recipes/paper-pivot-study-v1.json");
const REQUESTS: [&str; 2] = [
    include_str!("../../../examples/collage-recipes/field.request.json"),
    include_str!("../../../examples/collage-recipes/signal.request.json"),
];
const SCENES: [&str; 2] = [
    include_str!("../../../examples/collage-recipes/field.scene.json"),
    include_str!("../../../examples/collage-recipes/signal.scene.json"),
];

fn compile(request: &Value) -> Scene {
    let definition: RecipeDefinition = serde_json::from_str(DEFINITION).unwrap();
    let request: RecipeRequest = serde_json::from_value(request.clone()).unwrap();
    style::compile(&definition, &request).unwrap().scene
}

#[test]
fn both_requests_compile_and_keep_each_requested_pivot_fixed() {
    for (input, stored) in REQUESTS.into_iter().zip(SCENES) {
        let request: Value = serde_json::from_str(input).unwrap();
        let scene = compile(&request);
        let published = rve_scene::migrate_to_v35(&scene).unwrap();
        assert_eq!(
            serde_json::to_vec_pretty(&published).unwrap(),
            stored.as_bytes()
        );
        let instance = request["instance_id"].as_str().unwrap();
        for (part, base_x) in [("a", 85.0), ("b", 358.0)] {
            let px = request["parameters"][format!("{part}_pivot_x")]
                .as_f64()
                .unwrap();
            let py = request["parameters"][format!("{part}_pivot_y")]
                .as_f64()
                .unwrap();
            let owner = scene
                .layers
                .iter()
                .find(|l| l.id == format!("r.{instance}.{part}"))
                .unwrap();
            let Content::Composition { ref composition } = owner.content else {
                panic!("cutout must use its own group")
            };
            let group = scene
                .compositions
                .iter()
                .find(|c| &c.id == composition)
                .unwrap();
            // The child image is entirely inside the native group before owner rotation.
            let child = &group.layers[0];
            assert!(matches!(
                child.content,
                Content::Image {
                    width: 190.0,
                    height: 190.0,
                    ..
                }
            ));
            assert_eq!((child.transform.x, child.transform.y), (0.0, 0.0));
            assert!(group.width >= 190 && group.height >= 190);
            let track = |prop| {
                owner
                    .animations
                    .iter()
                    .find(|t| t.property == prop)
                    .unwrap()
            };
            let (x, y, angle) = (
                track(Property::X),
                track(Property::Y),
                track(Property::RotationDegrees),
            );
            for frame in [
                0, 17, 18, 23, 24, 54, 60, 90, 96, 138, 144, 186, 192, 234, 240, 276, 280, 299,
            ] {
                let theta = angle.evaluate(frame).to_radians();
                let world_x = x.evaluate(frame) + theta.cos() * px - theta.sin() * py;
                let world_y = y.evaluate(frame) + theta.sin() * px + theta.cos() * py;
                // This analytic invariant is independent of the recipe's expression tree.
                assert!((world_x - (base_x + px)).abs() < 1e-9);
                assert!((world_y - (108.0 + py)).abs() < 1e-9);
            }
        }
        let mut invalid = request.clone();
        invalid["parameters"]["a_pivot_x"] = 191.into();
        let definition: RecipeDefinition = serde_json::from_str(DEFINITION).unwrap();
        let invalid: RecipeRequest = serde_json::from_value(invalid).unwrap();
        assert!(style::compile(&definition, &invalid).is_err());
    }
}

#[test]
fn both_packs_render_independent_step_boundaries() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/collage-recipes");
    for input in REQUESTS {
        let request: Value = serde_json::from_str(input).unwrap();
        let scene = compile(&request);
        let mut renderer = Renderer::new(&scene, &root).unwrap();
        let frames: Vec<_> = [0, 17, 18, 23, 24]
            .into_iter()
            .map(|frame| renderer.render(&scene, frame).unwrap().rgba)
            .collect();
        assert_eq!(frames[0], frames[1]);
        assert_ne!(frames[1], frames[2]);
        assert_eq!(frames[2], frames[3]);
        assert_ne!(frames[3], frames[4]);
    }
}

#[test]
fn pivot_and_event_changes_affect_only_the_requested_cutout() {
    let mut request: Value = serde_json::from_str(REQUESTS[0]).unwrap();
    let before = compile(&request);
    request["parameters"]["a_pivot_x"] = 10.into();
    request["timeline"]["events"]["a_1"] = 30.into();
    let after = compile(&request);
    let owner = |scene: &Scene, part: &str| {
        scene
            .layers
            .iter()
            .find(|layer| layer.id == format!("r.field.{part}"))
            .unwrap()
            .clone()
    };
    assert_eq!(owner(&before, "b"), owner(&after, "b"));
    let a_before = owner(&before, "a");
    let a_after = owner(&after, "a");
    let rotation = |layer: &rve_scene::Layer| {
        layer
            .animations
            .iter()
            .find(|track| track.property == Property::RotationDegrees)
            .unwrap()
            .clone()
    };
    assert_ne!(
        rotation(&a_before).evaluate(24),
        rotation(&a_after).evaluate(24)
    );
    let x = |layer: &rve_scene::Layer| {
        layer
            .animations
            .iter()
            .find(|track| track.property == Property::X)
            .unwrap()
            .clone()
    };
    // Once both are at the same pose, changing pivot changes the owner translation.
    assert_ne!(x(&a_before).evaluate(30), x(&a_after).evaluate(30));
}
