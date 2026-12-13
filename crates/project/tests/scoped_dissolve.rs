//! Transactional source-over shot dissolves on the owner-local clock.
use rve_project::scene_edit::{apply_edit_operations, parse_edit_request};
use rve_render::{Backend, Renderer, RendererInputs};
use rve_scene::Scene;
use serde_json::{Value, json};

fn parse(value: &Value) -> Scene {
    rve_scene::parse_scene_bytes(&serde_json::to_vec(value).unwrap()).unwrap()
}

fn fixture() -> Value {
    json!({"schema_version":5,"name":"dissolve","width":8,"height":8,
        "fps":{"numerator":30,"denominator":1},"duration_frames":8,
        "background":[0,1,0,1],"fonts":[],"layers":[
            {"id":"old","content":{"type":"composition","composition":"red"},"color":[1,1,1,1]},
            {"id":"new","content":{"type":"composition","composition":"blue"},"color":[1,1,1,1]}],
        "compositions":[
            {"id":"red","width":8,"height":8,"duration_frames":8,"background":[1,0,0,1],"layers":[]},
            {"id":"blue","width":8,"height":8,"duration_frames":8,"background":[0,0,1,1],"layers":[]}]})
}

fn edit(scene: &Scene, ops: Value) -> Result<Scene, rve_project::ProjectError> {
    let bytes = serde_json::to_vec(&json!({"version":1,"operations":ops})).unwrap();
    apply_edit_operations(scene, &parse_edit_request(&bytes).unwrap())
}

#[test]
fn opaque_shots_dissolve_linearly_without_background_leak() {
    let scene = parse(&fixture());
    let original = scene.clone();
    let edited = edit(
        &scene,
        json!([{"type":"add_scoped_dissolve","outgoing":"old",
        "incoming":"new","start_frame":1,"end_frame":5}]),
    )
    .unwrap();
    assert_eq!(scene, original);
    let mut renderer =
        Renderer::new_with_inputs(&edited, RendererInputs::default(), Backend::Cpu).unwrap();
    // Linear-light 50% red + 50% blue encodes to approximately 188 in sRGB.
    for (frame, expected) in [
        (0, [255u8, 0, 0, 255]),
        (1, [255, 0, 0, 255]),
        (3, [188, 0, 188, 255]),
        (5, [0, 0, 255, 255]),
        (6, [0, 0, 255, 255]),
    ] {
        let rgba = renderer.render(&edited, frame).unwrap().rgba;
        let pixel = &rgba[(4 * 8 + 4) * 4..][..4];
        for channel in 0..4 {
            assert!(
                (i16::from(pixel[channel]) - i16::from(expected[channel])).abs() <= 1,
                "frame {frame}: {pixel:?}, expected {expected:?}"
            );
        }
    }
}

#[test]
fn rejects_incompatible_shots_and_rolls_back_late_errors() {
    let scene = parse(&fixture());
    let original = scene.clone();
    let op = |old: &str, new: &str, start, end| {
        json!({"type":"add_scoped_dissolve",
        "outgoing":old,"incoming":new,"start_frame":start,"end_frame":end})
    };
    for operations in [
        json!([op("new", "old", 1, 5)]),
        json!([op("old", "missing", 1, 5)]),
        json!([op("old", "new", 5, 5)]),
        json!([op("old", "new", 1, 8)]),
        json!([op("old", "new", 1, 5), op("old", "new", 1, 5)]),
    ] {
        assert!(edit(&scene, operations).is_err());
        assert_eq!(scene, original);
    }
    for mutation in [
        json!({"start_frame":2}),
        json!({"end_frame":5}),
        json!({"transform":{"opacity":0.5}}),
        json!({"animations":[{"property":"opacity","keyframes":[{"frame":0,"value":1}]}]}),
    ] {
        let mut value = fixture();
        for (key, item) in mutation.as_object().unwrap() {
            value["layers"][1][key] = item.clone();
        }
        let incompatible = parse(&value);
        let before = incompatible.clone();
        assert!(edit(&incompatible, json!([op("old", "new", 1, 5)])).is_err());
        assert_eq!(incompatible, before);
    }
    // A later invalid edit cannot publish a previously generated opacity track.
    assert!(
        edit(
            &scene,
            json!([op("old","new",1,5),
        {"type":"remove_scoped_layer","id":"missing"}])
        )
        .is_err()
    );
    assert_eq!(scene, original);
}

#[test]
fn shared_owner_uses_its_local_clock_and_rejects_short_child() {
    let mut value = fixture();
    let original_layers = value["layers"].take();
    value["layers"] = json!([
        {"id":"first","content":{"type":"composition","composition":"group"},"color":[1,1,1,1]},
        {"id":"second","content":{"type":"composition","composition":"group"},"color":[1,1,1,1],"start_frame":2}
    ]);
    value["compositions"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"group","width":8,"height":8,
        "duration_frames":8,"background":[0,0,0,0],"layers":original_layers}));
    let scene = parse(&value);
    let edited = edit(
        &scene,
        json!([{"type":"add_scoped_dissolve","composition":"group",
        "outgoing":"old","incoming":"new","start_frame":1,"end_frame":5}]),
    )
    .unwrap();
    let group = edited
        .compositions
        .iter()
        .find(|c| c.id == "group")
        .unwrap();
    assert_eq!(group.layers[1].animations[0].keyframes[0].frame, 1);
    assert_eq!(group.layers[1].animations[0].keyframes[1].frame, 5);
    // Both root instances keep the same shared definition and independent start times.
    assert_eq!(edited.layers[0].composition_frame(3), Some(3));
    assert_eq!(edited.layers[1].composition_frame(3), Some(1));
    let mut short = value;
    short["compositions"][1]["duration_frames"] = json!(5);
    let short = parse(&short);
    assert!(
        edit(
            &short,
            json!([{"type":"add_scoped_dissolve","composition":"group",
        "outgoing":"old","incoming":"new","start_frame":1,"end_frame":5}])
        )
        .is_err()
    );
}

#[test]
fn nonzero_shot_window_does_not_shift_opacity_keys() {
    let mut value = fixture();
    value["layers"][1]["start_frame"] = json!(1);
    let scene = parse(&value);
    let edited = edit(
        &scene,
        json!([{"type":"add_scoped_dissolve","outgoing":"old",
        "incoming":"new","start_frame":1,"end_frame":5}]),
    )
    .unwrap();
    let track = &edited.layers[1].animations[0];
    assert_eq!(track.keyframes[0].frame, 1);
    assert_eq!(track.keyframes[1].frame, 5);
    let mut renderer =
        Renderer::new_with_inputs(&edited, RendererInputs::default(), Backend::Cpu).unwrap();
    let pixel = |rgba: &[u8]| rgba[(4 * 8 + 4) * 4..][..4].to_vec();
    assert_eq!(
        pixel(&renderer.render(&edited, 1).unwrap().rgba),
        [255, 0, 0, 255]
    );
    assert_eq!(
        pixel(&renderer.render(&edited, 5).unwrap().rgba),
        [0, 0, 255, 255]
    );
}

#[test]
fn rejects_depth_sorted_owner_before_editing() {
    let camera = rve_scene::Camera {
        position: [0.0, 0.0, 0.0],
        projection: rve_scene::CameraProjection::Orthographic {
            pixels_per_unit: 1.0,
        },
        near: 0.1,
        far: 100.0,
        zoom: 1.0,
        roll_degrees: 0.0,
        order: rve_scene::CameraOrder::Depth,
        animations: Vec::new(),
    };
    let op = json!({"type":"add_scoped_dissolve","outgoing":"old","incoming":"new",
        "start_frame":1,"end_frame":5});
    let mut root = parse(&fixture());
    root.schema_version = 6;
    root.camera = Some(camera.clone());
    root.validate().unwrap();
    let before = root.clone();
    assert!(edit(&root, json!([op.clone()])).is_err());
    assert_eq!(root, before);
    let mut nested = fixture();
    let layers = nested["layers"].take();
    nested["layers"] = json!([{"id":"group-layer","content":{"type":"composition","composition":"group"},"color":[1,1,1,1]}]);
    nested["compositions"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"group","width":8,"height":8,
        "duration_frames":8,"background":[0,0,0,0],"layers":layers}));
    let mut nested = parse(&nested);
    nested.schema_version = 6;
    nested.compositions[2].camera = Some(camera);
    nested.validate().unwrap();
    let before = nested.clone();
    let mut scoped_op = op;
    scoped_op["composition"] = json!("group");
    assert!(edit(&nested, json!([scoped_op])).is_err());
    assert_eq!(nested, before);
}

#[test]
fn rejects_owner_rig_even_without_layer_attachment() {
    // Owner expressions can target layer opacity without a bone attachment.
    let rig = json!({"bones":[{"id":"root"}],"poses":[{"id":"idle","bones":[]}],
        "expressions":[{"id":"dim","parts":[{"layer":"new","delta":{"opacity":0.5}}]}],
        "playback":{"poses":[{"frame":0,"value":"idle","easing":{"type":"step"}}],
                    "expressions":[{"frame":0,"value":"dim","easing":{"type":"step"}}]}});
    let op = json!({"type":"add_scoped_dissolve","outgoing":"old","incoming":"new",
        "start_frame":1,"end_frame":5});
    let mut root = fixture();
    root["schema_version"] = json!(8);
    root["rig"] = rig.clone();
    let root = parse(&root);
    root.validate().unwrap();
    let before = root.clone();
    assert!(
        edit(&root, json!([op.clone()]))
            .unwrap_err()
            .to_string()
            .contains("owner rig")
    );
    assert_eq!(root, before);
    let mut nested = fixture();
    let layers = nested["layers"].take();
    nested["schema_version"] = json!(8);
    nested["layers"] = json!([{"id":"group-layer","content":{"type":"composition","composition":"group"},"color":[1,1,1,1]}]);
    nested["compositions"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"group","width":8,"height":8,
        "duration_frames":8,"background":[0,0,0,0],"layers":layers,"rig":rig}));
    let nested = parse(&nested);
    nested.validate().unwrap();
    let before = nested.clone();
    let mut scoped = op;
    scoped["composition"] = json!("group");
    assert!(
        edit(&nested, json!([scoped]))
            .unwrap_err()
            .to_string()
            .contains("owner rig")
    );
    assert_eq!(nested, before);
}
