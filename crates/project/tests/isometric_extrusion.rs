//! Independent geometry and rendering checks for the prepared isometric source.

use rve_project::style::{
    IsometricBlock, IsometricLayout, IsometricLayoutV2, RecipeRequest, compile,
    prepare_isometric_recipe, prepare_isometric_recipe_v2,
};
use rve_render::Renderer;
use serde_json::{Value, json};
use std::path::Path;

#[test]
fn extrusion_corners_use_independent_width_depth_and_height() {
    let layout: IsometricLayout = serde_json::from_value(json!({"version":1,"blocks":[{"x":100,"y":20,"width":80,"depth":40,"height":30,"lift":10}]})).unwrap();
    let definition = prepare_isometric_recipe(&layout).unwrap();
    let value = serde_json::to_value(definition).unwrap();
    // The front shared corner is (140,80); the extrusion ends 30 pixels below it.
    let left = &value["nodes"][0]["layer"]["content"]["shape"]["source"]["path"]["commands"];
    assert_eq!(left[0]["to"], json!([60.0, 40.0]));
    assert_eq!(left[1]["to"], json!([140.0, 80.0]));
    assert_eq!(left[2]["to"], json!([140.0, 110.0]));
    let right = &value["nodes"][1]["layer"]["content"]["shape"]["source"]["path"]["commands"];
    assert_eq!(right[1]["to"], json!([180.0, 60.0]));
    let top = &value["nodes"][2]["layer"]["content"]["shape"]["source"]["path"]["commands"];
    assert_eq!(top[0]["to"], json!([100.0, 20.0]));
    assert_eq!(top[3]["to"], json!([60.0, 40.0]));
    // Legacy serialization preserves signed-zero coordinates without an identity remapping.
    let mut signed = layout;
    signed.blocks[0].x = -0.0;
    signed.blocks[0].y = -0.0;
    let value = serde_json::to_value(prepare_isometric_recipe(&signed).unwrap()).unwrap();
    let point =
        &value["nodes"][2]["layer"]["content"]["shape"]["source"]["path"]["commands"][0]["to"];
    assert!(point[0].as_f64().unwrap().is_sign_negative());
    assert!(point[1].as_f64().unwrap().is_sign_negative());
}

#[test]
fn generated_packs_compile_render_and_reject_invalid_dimensions() {
    let packs = [
        (
            include_str!("../../../examples/isometric-recipes/terrace.layout.json"),
            include_str!("../../../examples/isometric-recipes/terrace.request.json"),
            include_str!("../../../examples/isometric-recipes/terrace.recipe.json"),
        ),
        (
            include_str!("../../../examples/isometric-recipes/tower.layout.json"),
            include_str!("../../../examples/isometric-recipes/tower.request.json"),
            include_str!("../../../examples/isometric-recipes/tower.recipe.json"),
        ),
    ];
    let mut scene_bytes = Vec::new();
    for (layout, request, stored) in packs {
        let layout: IsometricLayout = serde_json::from_str(layout).unwrap();
        let definition = prepare_isometric_recipe(&layout).unwrap();
        assert_eq!(
            serde_json::to_value(&definition).unwrap(),
            serde_json::from_str::<Value>(stored).unwrap()
        );
        let request: RecipeRequest = serde_json::from_str(request).unwrap();
        let scene = compile(&definition, &request).unwrap().scene;
        let mut renderer = Renderer::new(&scene, Path::new(".")).unwrap();
        let before = renderer.render(&scene, 0).unwrap().rgba;
        let after = renderer.render(&scene, 65).unwrap().rgba;
        assert_ne!(before, after);
        assert_eq!(after, renderer.render(&scene, 89).unwrap().rgba);
        scene_bytes.push(after);
    }
    assert_ne!(scene_bytes[0], scene_bytes[1]);
    let mut invalid: Value = serde_json::from_str(packs[0].0).unwrap();
    invalid["blocks"][0]["depth"] = json!(0);
    assert!(prepare_isometric_recipe(&serde_json::from_value(invalid).unwrap()).is_err());
    assert!(
        prepare_isometric_recipe(&IsometricLayout {
            version: 1,
            blocks: vec![]
        })
        .is_err()
    );
    let mut bad: IsometricLayout = serde_json::from_str(packs[0].0).unwrap();
    bad.blocks[0].width = f64::NAN;
    assert!(prepare_isometric_recipe(&bad).is_err());
    bad.blocks[0].width = 20.0;
    bad.blocks.resize(9, bad.blocks[0].clone());
    assert!(prepare_isometric_recipe(&bad).is_err());
}

#[test]
fn version_two_moves_all_faces_with_independent_event_clocks() {
    let layout: IsometricLayoutV2 = serde_json::from_str(include_str!(
        "../../../examples/isometric-recipes/assembly.layout.json"
    ))
    .unwrap();
    let definition = prepare_isometric_recipe_v2(&layout).unwrap();
    for input in [
        include_str!("../../../examples/isometric-recipes/assembly-a.request.json"),
        include_str!("../../../examples/isometric-recipes/assembly-b.request.json"),
    ] {
        let request: RecipeRequest = serde_json::from_str(input).unwrap();
        let scene = compile(&definition, &request).unwrap().scene;
        // Each face must receive identical y keys so the extrusion does not tear.
        for block in 0..2 {
            let faces = &scene.layers[block * 3..block * 3 + 3];
            let tracks: Vec<_> = faces
                .iter()
                .map(|layer| serde_json::to_value(&layer.animations).unwrap())
                .collect();
            assert_eq!(tracks[0], tracks[1]);
            assert_eq!(tracks[0], tracks[2]);
        }
        let mut renderer = Renderer::new(&scene, Path::new(".")).unwrap();
        let start = renderer.render(&scene, 0).unwrap().rgba;
        let middle = renderer.render(&scene, 30).unwrap().rgba;
        let end = renderer.render(&scene, 70).unwrap().rgba;
        assert_ne!(start, middle);
        assert_ne!(middle, end);
        assert_eq!(end, renderer.render(&scene, 89).unwrap().rgba);
    }
    // Existing callers can continue constructing the original public struct literally.
    let legacy = IsometricLayout {
        version: 1,
        blocks: vec![IsometricBlock {
            x: 0.0,
            y: 0.0,
            width: 20.0,
            depth: 20.0,
            height: 20.0,
            lift: 0.0,
        }],
    };
    assert!(prepare_isometric_recipe(&legacy).is_ok());
    assert!(
        serde_json::from_str::<IsometricLayout>(include_str!(
            "../../../examples/isometric-recipes/assembly.layout.json"
        ))
        .is_err()
    );
    let mut conflict = layout.clone();
    conflict.blocks[0].lift = 1.0;
    assert!(prepare_isometric_recipe_v2(&conflict).is_err());
    let mut invalid = layout;
    invalid.blocks[0].entrance.as_mut().unwrap().end_event = "bad.event".into();
    assert!(prepare_isometric_recipe_v2(&invalid).is_err());
    let mut request: Value = serde_json::from_str(include_str!(
        "../../../examples/isometric-recipes/assembly-a.request.json"
    ))
    .unwrap();
    // Distinct names do not imply ordered frames: compilation validates actual request values.
    for frame in [25, 26] {
        request["timeline"]["events"]["first_in"] = json!(frame);
        let invalid_request: RecipeRequest = serde_json::from_value(request.clone()).unwrap();
        assert!(compile(&definition, &invalid_request).is_err());
    }
}

#[test]
fn version_three_fits_motion_envelopes_and_preserves_projection() {
    use rve_project::style::{IsometricLayoutV3, prepare_isometric_recipe_v3};
    let mut layout: IsometricLayoutV3 = serde_json::from_value(json!({
        "version":3,"blocks":[{"x":100,"y":20,"width":80,"depth":40,"height":30,"lift":0,
            "entrance":{"distance":20,"start_event":"first_in","end_event":"first_settled"}}],
        "fit":{"x":10,"y":20,"width":260,"height":240,"padding":10}
    }))
    .unwrap();
    let definition = prepare_isometric_recipe_v3(&layout).unwrap();
    let value = serde_json::to_value(&definition).unwrap();
    // Independent envelope: x=60..180, y=0..110, scale=2, translation=(-100,30).
    let path = &value["nodes"][2]["layer"]["content"]["shape"]["source"]["path"]["commands"];
    assert_eq!(path[0]["to"], json!([100.0, 70.0]));
    assert_eq!(path[1]["to"], json!([260.0, 150.0]));
    assert_eq!(path[3]["to"], json!([20.0, 110.0]));
    assert_eq!(
        value["nodes"][0]["layer"]["animations"][0]["keyframes"][0]["value"]["value"],
        json!(-40.0)
    );
    let mut request: Value = serde_json::from_str(include_str!(
        "../../../examples/isometric-recipes/assembly-a.request.json"
    ))
    .unwrap();
    request["recipe"]["revision"] = json!(3);
    request["canvas"]["width"] = json!(320);
    request["canvas"]["height"] = json!(300);
    let scene = compile(
        &definition,
        &serde_json::from_value::<RecipeRequest>(request).unwrap(),
    )
    .unwrap()
    .scene;
    let mut renderer = Renderer::new(&scene, Path::new(".")).unwrap();
    let mut frames = Vec::new();
    for frame in [0, 12, 25, 89] {
        let image = renderer.render(&scene, frame).unwrap().rgba;
        let background = &image[0..4];
        let mut count = 0;
        for (index, pixel) in image.chunks_exact(4).enumerate() {
            if pixel != background {
                count += 1;
                let (x, y) = (index % 320, index / 320);
                // Raster antialiasing may touch one extra sample; geometry stays inset by ten.
                assert!((19..=260).contains(&x) && (29..=250).contains(&y));
            }
        }
        assert!(count > 1000);
        frames.push(image);
    }
    assert_ne!(frames[0], frames[1]);
    assert_eq!(frames[2], frames[3]);
    // The same source can shrink to a portrait box; sub-unit geometry is valid after fitting.
    layout.fit.width = 40.0;
    layout.fit.height = 100.0;
    layout.fit.padding = 4.0;
    assert!(prepare_isometric_recipe_v3(&layout).is_ok());
    for padding in [-1.0, 20.0, f64::NAN] {
        layout.fit.padding = padding;
        assert!(prepare_isometric_recipe_v3(&layout).is_err());
    }
    layout.fit.padding = 4.0;
    layout.blocks[0].width = 0.0;
    assert!(prepare_isometric_recipe_v3(&layout).is_err());
}

#[test]
fn fitted_labels_use_editable_slots_and_event_timed_opacity() {
    use rve_project::style::{IsometricLayoutV4, prepare_isometric_recipe_v4};
    let mut layout: IsometricLayoutV4 = serde_json::from_value(json!({
        "version":4,
        "blocks":[{"x":100,"y":20,"width":80,"depth":40,"height":30,"lift":0,
            "entrance":{"distance":20,"start_event":"first_in","end_event":"first_settled"}}],
        "fit":{"x":10,"y":20,"width":260,"height":240,"padding":10},
        "labels":[{"slot":"heading","font":"sans","color":"ink","x":22,"y":12,
            "size":20,"max_width":270,"fade":{"start_event":"first_in","end_event":"first_settled"}}]
    })).unwrap();
    let definition = prepare_isometric_recipe_v4(&layout).unwrap();
    let value = serde_json::to_value(&definition).unwrap();
    assert_eq!(value["revision"], 4);
    assert_eq!(
        value["nodes"][3]["layer"]["content"]["text"]["name"],
        "heading"
    );
    assert_eq!(
        value["nodes"][3]["layer"]["animations"][0]["property"],
        "opacity"
    );
    let mut request: Value = serde_json::from_str(include_str!(
        "../../../examples/isometric-recipes/fitted-landscape.request.json"
    ))
    .unwrap();
    request["recipe"]["revision"] = json!(4);
    request["content"]["text"]["heading"] = json!("A clear label");
    request["theme"]["ink"] = json!([0.04, 0.07, 0.10, 1.0]);
    request["fonts"] =
        json!([{"id":"sans","path":"assets/fonts/NotoSans-Regular.ttf","family":"Noto Sans"}]);
    let request: RecipeRequest = serde_json::from_value(request).unwrap();
    let scene = compile(&definition, &request).unwrap().scene;
    let label = scene.layers.iter().find(|layer| matches!(&layer.content, rve_scene::Content::Text { text, .. } if text == "A clear label")).unwrap();
    assert_eq!(label.animations.len(), 1);
    assert_eq!(label.animations[0].keyframes[0].frame, 0);
    assert_eq!(label.animations[0].keyframes[1].frame, 25);
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/hud-recipes");
    let mut renderer = Renderer::new(&scene, &root).unwrap();
    // Text must appear in the declared upper-left region by the fade endpoint.
    let first = renderer.render(&scene, 0).unwrap().rgba;
    let last = renderer.render(&scene, 25).unwrap().rgba;
    let width = scene.width as usize;
    let mut changes = 0;
    for y in 12..40 {
        for x in 22..250 {
            let i = (y * width + x) * 4;
            if first[i..i + 4] != last[i..i + 4] {
                changes += 1;
            }
        }
    }
    assert!(changes > 20);
    // At the same frame, changing only the slot must change the rendered glyphs.
    let mut alternate = request.clone();
    alternate
        .content
        .text
        .insert("heading".into(), "Different words".into());
    let alternative = compile(&definition, &alternate).unwrap().scene;
    let mut alternative_renderer = Renderer::new(&alternative, &root).unwrap();
    let alternate_pixels = alternative_renderer.render(&alternative, 25).unwrap().rgba;
    assert_ne!(last, alternate_pixels);
    // Duplicate event names, malformed names and non-finite dimensions are rejected.
    layout.labels[0].fade.as_mut().unwrap().end_event = "first_in".into();
    assert!(prepare_isometric_recipe_v4(&layout).is_err());
    layout.labels[0].fade = None;
    layout.labels[0].slot = "bad slot".into();
    assert!(prepare_isometric_recipe_v4(&layout).is_err());
    layout.labels[0].slot = "heading".into();
    layout.labels[0].size = f64::NAN;
    assert!(prepare_isometric_recipe_v4(&layout).is_err());
}
