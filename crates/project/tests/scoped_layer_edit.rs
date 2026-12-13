//! Scoped composition edits preserve shared definitions and transaction semantics.

use rve_project::scene_edit::{
    EDIT_REQUEST_VERSION, EditOperation, EditRequest, MAX_EDIT_REQUEST_BYTES,
    apply_edit_operations, parse_edit_request,
};
use rve_scene::{Content, Scene, Transform};

fn fixture() -> Scene {
    // Root and local layers deliberately share an ID to exercise owner scoping.
    let input = serde_json::json!({
        "schema_version": 5, "name":"scoped-edit", "width":64, "height":64,
        "fps":{"numerator":30,"denominator":1}, "duration_frames":10,
        "background":[0,0,0,1], "fonts":[],
        "layers":[
            {"id":"shared", "content":{"type":"rect","width":8,"height":8}, "color":[1,1,1,1]},
            {"id":"instance-a", "content":{"type":"composition","composition":"chapter"}, "color":[1,1,1,1]},
            {"id":"instance-b", "content":{"type":"composition","composition":"chapter"}, "color":[1,1,1,1]}
        ],
        "compositions":[{
            "id":"chapter", "width":64, "height":64, "duration_frames":10,
            "background":[0,0,0,0],
            "layers":[{"id":"shared", "content":{"type":"rect","width":8,"height":8}, "color":[1,0,0,1]}]
        }]
    });
    rve_scene::parse_scene_bytes(&serde_json::to_vec(&input).unwrap()).unwrap()
}

#[test]
fn scoped_content_respects_legacy_schema_and_request_byte_ceiling() {
    let mut scene = fixture();
    // Supply the referenced PNG so the version gate is the decisive failure.
    scene.assets.push(
        serde_json::from_value(serde_json::json!({
            "id":"photo", "path":"photo.png", "kind":"png"
        }))
        .unwrap(),
    );
    scene.validate().unwrap();
    let original = scene.clone();
    for (owner, mask) in [
        (None, false),
        (None, true),
        (Some("chapter"), false),
        (Some("chapter"), true),
    ] {
        let setup = if mask {
            vec![
                serde_json::json!({"type":"set_scoped_layer_mask","composition":owner,
                "id":"shared","mask":{"content":{"type":"circle","radius":2}}}),
            ]
        } else {
            Vec::new()
        };
        let mut operations = setup;
        operations.push(serde_json::json!({"type":"replace_scoped_layer_content",
            "composition":owner, "id":"shared", "mask":mask,
            "content":{"type":"indexed_image","asset":"photo","width":4,"height":4}}));
        let bytes =
            serde_json::to_vec(&serde_json::json!({"version":1,"operations":operations})).unwrap();
        let error =
            apply_edit_operations(&scene, &parse_edit_request(&bytes).unwrap()).unwrap_err();
        assert!(error.to_string().contains("schema v12"), "{error}");
        assert_eq!(scene, original);
    }

    // The full typed request is counted before mutation, even when a later edit shrinks it.
    let oversized = serde_json::json!({"version":1,"operations":[
        {"type":"replace_scoped_layer_content","composition":"chapter","id":"shared",
         "content":{"type":"image","asset":"x".repeat(MAX_EDIT_REQUEST_BYTES),"width":1,"height":1}},
        {"type":"replace_scoped_layer_content","composition":"chapter","id":"shared",
         "content":{"type":"circle","radius":1}}
    ]});
    let bytes = serde_json::to_vec(&oversized).unwrap();
    assert!(bytes.len() > MAX_EDIT_REQUEST_BYTES);
    assert!(parse_edit_request(&bytes).is_err());
    let typed: EditRequest = serde_json::from_value(oversized).unwrap();
    assert!(apply_edit_operations(&scene, &typed).is_err());
    assert_eq!(scene, original);
}

fn request(operations: Vec<EditOperation>) -> EditRequest {
    EditRequest {
        version: EDIT_REQUEST_VERSION,
        operations,
    }
}

#[test]
fn scoped_transform_anchor_round_trips_and_is_rejected_for_legacy_scene() {
    let mut scene = fixture();
    let input = br#"{"version":1,"operations":[{"type":"set_scoped_layer_transform","composition":"chapter","id":"shared","transform":{"x":5,"rotation_degrees":90,"anchor":[4,4]}}]}"#;
    let edit = parse_edit_request(input).unwrap();
    // A Scene5 request cannot introduce a feature from the Scene34 contract.
    assert!(apply_edit_operations(&scene, &edit).is_err());
    scene.schema_version = 34;
    let edited = apply_edit_operations(&scene, &edit).unwrap();
    assert_eq!(
        edited.compositions[0].layers[0].transform.anchor,
        Some([4.0, 4.0])
    );
    assert_eq!(edited.layers[0].transform.anchor, None);
    let bytes = serde_json::to_vec(&edited).unwrap();
    let reloaded = rve_scene::parse_scene_bytes(&bytes).unwrap();
    assert_eq!(
        reloaded.compositions[0].layers[0].transform.anchor,
        Some([4.0, 4.0])
    );
}

#[test]
fn scoped_timeline_retimes_shared_shots_and_rejects_invalid_transactions() {
    let scene = fixture();
    let original = scene.clone();
    // An alternate two-iteration clock changes the local frame without replacing the layer.
    let timeline = serde_json::json!({"stages":[{"stagger_index":0,"mapping":{
        "start_frame":0,"delay_frames":0,"stagger_frames":0,
        "duration_frames":4,"iterations":2,"direction":"alternate"
    }}]});
    let run = |source: &Scene, ops: serde_json::Value| {
        let bytes = serde_json::to_vec(&serde_json::json!({"version":1,"operations":ops})).unwrap();
        apply_edit_operations(source, &parse_edit_request(&bytes).unwrap())
    };
    let edited = run(&scene, serde_json::json!([
        {"type":"set_scoped_layer_timeline","composition":"chapter","id":"shared","timeline":timeline},
        {"type":"set_scoped_layer_timeline","id":"instance-a","timeline":timeline}
    ])).unwrap();
    assert_eq!(scene, original);
    assert_eq!(edited.compositions[0].layers[0].local_frame(4), Some(3));
    assert_eq!(edited.layers[1].composition_frame(4), Some(3));
    assert_eq!(edited.layers[2].composition_frame(4), Some(4));
    assert_eq!(edited.layers[1].composition_frame(8), None);
    let mut nonzero_window = edited.clone();
    nonzero_window.layers[1].start_frame = 2;
    // Explicit mappings receive the owner clock, not the layer-relative clock.
    assert_eq!(nonzero_window.layers[1].composition_frame(2), Some(2));
    assert!(!nonzero_window.layers[1].is_active(1, 10));
    assert!(nonzero_window.layers[1].is_active(2, 10));
    let restored = run(
        &edited,
        serde_json::json!([
            {"type":"remove_scoped_layer_timeline","composition":"chapter","id":"shared"},
            {"type":"remove_scoped_layer_timeline","id":"instance-a"}
        ]),
    )
    .unwrap();
    assert_eq!(restored, original);
    for ops in [
        serde_json::json!([{"type":"remove_scoped_layer_timeline","id":"shared"}]),
        serde_json::json!([{"type":"set_scoped_layer_timeline","id":"shared","timeline":{"stages":[]}}]),
        serde_json::json!([{"type":"set_scoped_layer_timeline","id":"instance-a","timeline":timeline},
            {"type":"remove_scoped_layer_timeline","id":"missing"}]),
    ] {
        assert!(run(&scene, ops).is_err());
        assert_eq!(scene, original);
    }
    // A valid timeline remains illegal on the legacy schema and must not mutate it.
    let mut legacy: serde_json::Value = serde_json::to_value(&scene).unwrap();
    legacy["schema_version"] = serde_json::json!(1);
    legacy.as_object_mut().unwrap().remove("compositions");
    legacy["layers"] = serde_json::json!([{"id":"shared","content":{"type":"circle","radius":2},"color":[1,1,1,1]}]);
    let legacy = rve_scene::parse_scene_bytes(&serde_json::to_vec(&legacy).unwrap()).unwrap();
    let before = legacy.clone();
    assert!(run(&legacy, serde_json::json!([{"type":"set_scoped_layer_timeline","id":"shared","timeline":timeline}])).is_err());
    assert_eq!(legacy, before);
}

#[test]
fn scoped_timeline_changes_one_shared_instance_render_clock() {
    use rve_render::{Backend, Renderer, RendererInputs};
    let source = rve_scene::parse_scene_bytes(&serde_json::to_vec(&serde_json::json!({
        "schema_version":5,"name":"retime-render","width":64,"height":32,
        "fps":{"numerator":30,"denominator":1},"duration_frames":10,
        "background":[0,0,0,1],"fonts":[],
        "compositions":[{"id":"shot","width":32,"height":32,"duration_frames":10,
            "background":[0,0,0,0],"layers":[{"id":"subject","color":[1,1,1,1],
            "content":{"type":"rect","width":4,"height":4},
            "transform":{"x":4,"y":12},"animations":[{"property":"x","keyframes":[
                {"frame":0,"value":4},{"frame":8,"value":20}]}]}]}],
        "layers":[{"id":"a","content":{"type":"composition","composition":"shot"},"color":[1,1,1,1]},
            {"id":"b","content":{"type":"composition","composition":"shot"},"color":[1,1,1,1],"transform":{"x":32}}]
    })).unwrap()).unwrap();
    let timeline = serde_json::json!({"stages":[{"stagger_index":0,"mapping":{
        "start_frame":0,"delay_frames":0,"stagger_frames":0,"duration_frames":4,
        "iterations":2,"direction":"alternate"}}]});
    let bytes = serde_json::to_vec(&serde_json::json!({"version":1,"operations":[
        {"type":"set_scoped_layer_timeline","id":"a","timeline":timeline}
    ]}))
    .unwrap();
    let edited = apply_edit_operations(&source, &parse_edit_request(&bytes).unwrap()).unwrap();
    let render = |scene: &Scene, frame| {
        Renderer::new_with_inputs(scene, RendererInputs::default(), Backend::Cpu)
            .unwrap()
            .render(scene, frame)
            .unwrap()
            .rgba
    };
    let before2 = render(&source, 2);
    let before5 = render(&source, 5);
    let after5 = render(&edited, 5);
    // At owner frame 5, alternate iteration maps instance A to local frame 2.
    let crop = |rgba: &[u8], left: usize| -> Vec<u8> {
        (0..32)
            .flat_map(|y| {
                rgba[(y * 64 + left) * 4..(y * 64 + left + 32) * 4]
                    .iter()
                    .copied()
            })
            .collect()
    };
    assert_ne!(crop(&before2, 0), crop(&before5, 0));
    assert_eq!(crop(&after5, 0), crop(&before2, 0));
    assert_eq!(crop(&after5, 32), crop(&before5, 32));
}

#[test]
fn scoped_mask_tracks_preserve_layer_tracks_and_fail_atomically() {
    let mut scene = fixture();
    // Both owners deliberately use the same layer ID; edits address the owner first.
    let mask = serde_json::from_value(serde_json::json!({
        "content":{"type":"circle","radius":2}
    }))
    .unwrap();
    scene.layers[0].mask = Some(mask);
    scene.compositions[0].layers[0].mask = scene.layers[0].mask.clone();
    scene.validate().unwrap();
    let original = scene.clone();
    let run = |source: &Scene, operations: serde_json::Value| {
        let bytes =
            serde_json::to_vec(&serde_json::json!({"version":1,"operations":operations})).unwrap();
        apply_edit_operations(source, &parse_edit_request(&bytes).unwrap())
    };
    let x = serde_json::json!({"property":"x","keyframes":[{"frame":0,"value":0.0},{"frame":8,"value":8.0}]});
    let x_new = serde_json::json!({"property":"x","keyframes":[{"frame":0,"value":2.0},{"frame":8,"value":6.0}]});
    let edited = run(
        &scene,
        serde_json::json!([
            {"type":"add_scoped_mask_track","composition":"chapter","id":"shared","track":x}
        ]),
    )
    .unwrap();
    assert_eq!(scene, original);
    assert!(
        edited.layers[0]
            .mask
            .as_ref()
            .unwrap()
            .animations
            .is_empty()
    );
    assert!(edited.compositions[0].layers[0].animations.is_empty());
    let mask = edited.compositions[0].layers[0].mask.as_ref().unwrap();
    assert_eq!(mask.evaluated_transform(4).x, 4.0);
    // Both composition instances still reference the single edited definition.
    assert_eq!(edited.layers[1].content, edited.layers[2].content);
    let replaced = run(&edited, serde_json::json!([
        {"type":"replace_scoped_mask_track","composition":"chapter","id":"shared","track":x_new},
        {"type":"add_scoped_mask_track","id":"shared","track":x}
    ])).unwrap();
    assert_eq!(
        replaced.compositions[0].layers[0]
            .mask
            .as_ref()
            .unwrap()
            .evaluated_transform(0)
            .x,
        2.0
    );
    assert_eq!(
        replaced.layers[0]
            .mask
            .as_ref()
            .unwrap()
            .evaluated_transform(4)
            .x,
        4.0
    );
    let removed = run(
        &replaced,
        serde_json::json!([
            {"type":"remove_scoped_mask_track","composition":"chapter","id":"shared","property":"x"}
        ]),
    )
    .unwrap();
    assert!(
        removed.compositions[0].layers[0]
            .mask
            .as_ref()
            .unwrap()
            .animations
            .is_empty()
    );
    assert_eq!(removed.layers[0].mask.as_ref().unwrap().animations.len(), 1);
    let replaced_before_failures = replaced.clone();

    for invalid in [
        serde_json::json!({"type":"add_scoped_mask_track","id":"shared","track":x}),
        serde_json::json!({"type":"replace_scoped_mask_track","id":"shared","track":{"property":"y","keyframes":[{"frame":0,"value":0.0}]}}),
        serde_json::json!({"type":"remove_scoped_mask_track","id":"shared","property":"y"}),
        serde_json::json!({"type":"remove_scoped_mask_track","id":"instance-a","property":"x"}),
        serde_json::json!({"type":"remove_scoped_mask_track","composition":"missing","id":"shared","property":"x"}),
        serde_json::json!({"type":"add_scoped_mask_track","id":"shared","track":{"property":"y","keyframes":[{"frame":11,"value":0.0}]}}),
    ] {
        // An error after another valid operation must not alter the source scene.
        let request = serde_json::json!([
            {"type":"remove_scoped_mask_track","id":"shared","property":"x"}, invalid
        ]);
        // For the duplicate case use the unmodified source to keep its existing x track.
        if request[1]["type"] == "add_scoped_mask_track" && request[1]["track"]["property"] == "x" {
            assert!(run(&replaced, serde_json::json!([request[1].clone()])).is_err());
        } else {
            assert!(run(&replaced, request).is_err());
        }
        assert_eq!(scene, original);
        assert_eq!(replaced, replaced_before_failures);
    }
    // Scene1 cannot acquire a mask merely because the track operation succeeds first.
    let legacy_json = serde_json::json!({
        "schema_version":1,"name":"legacy","width":64,"height":64,
        "fps":{"numerator":30,"denominator":1},"duration_frames":10,
        "background":[0,0,0,1],"fonts":[],"layers":[
            {"id":"shape","content":{"type":"rect","width":8,"height":8},"color":[1,1,1,1]}
        ]
    });
    let legacy = rve_scene::parse_scene_bytes(&serde_json::to_vec(&legacy_json).unwrap()).unwrap();
    let before = legacy.clone();
    let rejected = run(
        &legacy,
        serde_json::json!([
            {"type":"set_scoped_layer_mask","id":"shape","mask":{"content":{"type":"circle","radius":2}}},
            {"type":"add_scoped_mask_track","id":"shape","track":x}
        ]),
    );
    assert!(rejected.is_err());
    assert_eq!(legacy, before);
}

#[test]
fn scoped_gradient_edits_preserve_owners_and_validate_atomically() {
    let scene = fixture();
    let before = scene.clone();
    // Set a definition-local gradient while keeping the same-named root layer intact.
    let set = br#"{"version":1,"operations":[{"type":"set_scoped_layer_gradient",
      "composition":"chapter","id":"shared","gradient":{"type":"linear",
      "start":[0,0],"end":[8,0],"stops":[{"offset":0,"color":[1,0,0,1]},
      {"offset":1,"color":[0,0,1,1]}]}}]}"#;
    let updated = apply_edit_operations(&scene, &parse_edit_request(set).unwrap()).unwrap();
    assert_eq!(scene, before);
    assert!(updated.layers[0].gradient.is_none());
    let gradient = &updated.compositions[0].layers[0].gradient;
    assert!(matches!(gradient, Some(rve_scene::Gradient::Linear { .. })));
    for instance in &updated.evaluate_tree(0).unwrap().layers[1..] {
        assert_eq!(
            &instance.child.as_ref().unwrap().layers[0].layer.gradient,
            gradient
        );
    }
    let remove = br#"{"version":1,"operations":[{"type":"remove_scoped_layer_gradient",
      "composition":"chapter","id":"shared"}]}"#;
    assert_eq!(
        apply_edit_operations(&updated, &parse_edit_request(remove).unwrap()).unwrap(),
        scene
    );
    assert!(apply_edit_operations(&scene, &parse_edit_request(remove).unwrap()).is_err());
    // A later invalid radial gradient must reject an earlier valid root edit.
    let invalid = br#"{"version":1,"operations":[
      {"type":"set_scoped_layer_color","id":"shared","color":[0,1,0,1]},
      {"type":"set_scoped_layer_gradient","composition":"chapter","id":"shared",
       "gradient":{"type":"radial","center":[0,0],"radius":0,
       "stops":[{"offset":0,"color":[1,0,0,1]},{"offset":1,"color":[0,0,1,1]}]}}]}"#;
    assert!(apply_edit_operations(&scene, &parse_edit_request(invalid).unwrap()).is_err());
    assert_eq!(scene, before);
    // Explicit payload is mandatory, preventing an accidental silent removal.
    assert!(
        parse_edit_request(
            br#"{"version":1,"operations":[{"type":"set_scoped_layer_gradient","id":"shared"}]}"#
        )
        .is_err()
    );
    // Scene v1 predates gradients; a set must not change its source.
    let mut legacy = scene.clone();
    legacy.schema_version = 1;
    legacy.compositions.clear();
    legacy.layers.truncate(1);
    legacy.validate().unwrap();
    let legacy_before = legacy.clone();
    let root_set = br#"{"version":1,"operations":[{"type":"set_scoped_layer_gradient",
      "id":"shared","gradient":{"type":"linear","start":[0,0],"end":[8,0],
      "stops":[{"offset":0,"color":[1,0,0,1]},{"offset":1,"color":[0,0,1,1]}]}}]}"#;
    assert!(apply_edit_operations(&legacy, &parse_edit_request(root_set).unwrap()).is_err());
    assert_eq!(legacy, legacy_before);
}

#[test]
fn scoped_effect_chains_preserve_order_and_validate_transactionally() {
    let scene = fixture();
    let original = scene.clone();
    // The same local ID in different owners must never select the root by accident.
    let bytes = br#"{"version":1,"operations":[
        {"type":"set_scoped_layer_effects","id":"shared","composition":"chapter",
         "effects":[{"type":"blur","sigma":1.0},{"type":"glow","sigma":1.0,"color":[0,0,0,1],"intensity":1.0}]}
    ]}"#;
    let edited = apply_edit_operations(&scene, &parse_edit_request(bytes).unwrap()).unwrap();
    assert_eq!(scene, original);
    assert!(edited.layers[0].effects.is_empty());
    let chain = &edited.compositions[0].layers[0].effects;
    assert!(matches!(chain[0], rve_scene::Effect::Blur { .. }));
    assert!(matches!(chain[1], rve_scene::Effect::Glow { .. }));
    let tree = edited.evaluate_tree(0).unwrap();
    for instance in &tree.layers[1..] {
        assert_eq!(
            instance.child.as_ref().unwrap().layers[0].layer.effects,
            *chain
        );
    }
    let clear = br#"{"version":1,"operations":[{"type":"set_scoped_layer_effects",
        "composition":"chapter","id":"shared","effects":[]}]}"#;
    assert_eq!(
        apply_edit_operations(&edited, &parse_edit_request(clear).unwrap()).unwrap(),
        scene
    );

    // A rejected later operation must not publish an earlier valid replacement.
    for invalid in [
        br#"{"version":1,"operations":[{"type":"set_scoped_layer_effects","id":"shared","effects":[{"type":"blur","sigma":1.0}]},{"type":"set_scoped_layer_effects","composition":"chapter","id":"shared","effects":[{"type":"blur","sigma":-1.0}]}]}"#.as_slice(),
        br#"{"version":1,"operations":[{"type":"set_scoped_layer_effects","composition":"chapter","id":"shared","effects":[{"type":"pixel_grid","cell_px":[2,2]}]}]}"#,
        br#"{"version":1,"operations":[{"type":"set_scoped_layer_effects","composition":"missing","id":"shared","effects":[]}]}"#,
    ] {
        assert!(apply_edit_operations(&scene, &parse_edit_request(invalid).unwrap()).is_err());
        assert_eq!(scene, original);
    }
}

#[test]
fn scoped_layer_structure_edits_preserve_owner_and_reject_invalid_transactions() {
    let scene = fixture();
    let original = scene.clone();
    // The same layer ID is legal in another owner, but duplicates in one owner are not.
    let raw = br#"{"version":1,"operations":[
        {"type":"add_scoped_layer","composition":"chapter","index":0,"layer":{"id":"new","content":{"type":"rect","width":4,"height":4},"color":[0,1,0,1]}},
        {"type":"move_scoped_layer","composition":"chapter","id":"new","index":1}
    ]}"#;
    let edited = apply_edit_operations(&scene, &parse_edit_request(raw).unwrap()).unwrap();
    assert_eq!(scene, original);
    assert_eq!(edited.layers, original.layers);
    assert_eq!(
        edited.compositions[0]
            .layers
            .iter()
            .map(|l| l.id.as_str())
            .collect::<Vec<_>>(),
        vec!["shared", "new"]
    );
    // Both root instances evaluate the same newly edited shared definition.
    let evaluated = edited.evaluate_tree(0).unwrap();
    for instance in &evaluated.layers[1..] {
        assert_eq!(instance.child.as_ref().unwrap().layers.len(), 2);
    }
    let removed = apply_edit_operations(
        &edited,
        &request(vec![EditOperation::RemoveScopedLayer {
            composition: Some("chapter".into()),
            id: "new".into(),
        }]),
    )
    .unwrap();
    assert_eq!(removed, original);
    // Omitting the owner targets root, even when the child has the same ID.
    let root_add = br#"{"version":1,"operations":[{"type":"add_scoped_layer","layer":{"id":"root-new","content":{"type":"rect","width":1,"height":1},"color":[1,1,1,1]}},{"type":"move_scoped_layer","id":"root-new","index":0}]}"#;
    let root_edited =
        apply_edit_operations(&scene, &parse_edit_request(root_add).unwrap()).unwrap();
    assert_eq!(root_edited.layers[0].id, "root-new");
    assert_eq!(root_edited.compositions, original.compositions);
    let bad = [
        br#"{"version":1,"operations":[{"type":"add_scoped_layer","composition":"chapter","index":0,"layer":{"id":"shared","content":{"type":"rect","width":1,"height":1},"color":[1,1,1,1]}}]}"#.as_slice(),
        // Insertion must not permit an index beyond the final append position.
        br#"{"version":1,"operations":[{"type":"add_scoped_layer","composition":"chapter","index":2,"layer":{"id":"new","content":{"type":"rect","width":1,"height":1},"color":[1,1,1,1]}}]}"#,
        br#"{"version":1,"operations":[{"type":"move_scoped_layer","composition":"chapter","id":"shared","index":1}]}"#,
        br#"{"version":1,"operations":[{"type":"remove_scoped_layer","composition":"absent","id":"shared"}]}"#,
        br#"{"version":1,"operations":[{"type":"remove_scoped_layer","composition":"chapter","id":"missing"}]}"#,
        br#"{"version":1,"operations":[{"type":"add_scoped_layer","composition":"chapter","layer":{"id":"bad","content":{"type":"composition","composition":"missing"},"color":[1,1,1,1]}}]}"#,
        // A definition cannot contain an instance of itself.
        br#"{"version":1,"operations":[{"type":"add_scoped_layer","composition":"chapter","layer":{"id":"cycle","content":{"type":"composition","composition":"chapter"},"color":[1,1,1,1]}}]}"#,
    ];
    for bytes in bad {
        assert!(apply_edit_operations(&scene, &parse_edit_request(bytes).unwrap()).is_err());
        assert_eq!(scene, original);
    }
    let invalid_key = br#"{"version":1,"operations":[{"type":"remove_scoped_layer","id":"shared","unexpected":1}]}"#;
    assert!(parse_edit_request(invalid_key).is_err());
    // A later failed operation must discard earlier candidate modifications.
    let transaction = br#"{"version":1,"operations":[{"type":"remove_scoped_layer","composition":"chapter","id":"shared"},{"type":"remove_scoped_layer","composition":"chapter","id":"missing"}]}"#;
    assert!(apply_edit_operations(&scene, &parse_edit_request(transaction).unwrap()).is_err());
    assert_eq!(scene, original);
}

#[test]
fn edits_named_definition_without_changing_root_or_source() {
    let scene = fixture();
    let original = scene.clone();
    let transform = Transform {
        x: 12.0,
        y: -3.0,
        ..Default::default()
    };
    let edited = apply_edit_operations(
        &scene,
        &request(vec![
            EditOperation::SetScopedLayerTransform {
                id: "shared".into(),
                composition: Some("chapter".into()),
                transform,
            },
            EditOperation::SetScopedLayerColor {
                id: "shared".into(),
                composition: Some("chapter".into()),
                color: [0.1, 0.2, 0.3, 1.0],
            },
        ]),
    )
    .unwrap();
    assert_eq!(edited.compositions[0].layers[0].transform, transform);
    assert_eq!(edited.compositions[0].layers[0].color, [0.1, 0.2, 0.3, 1.0]);
    assert_eq!(edited.layers, original.layers);
    // Both existing instances continue to resolve the same changed definition.
    for layer in &edited.layers[1..] {
        assert!(
            matches!(&layer.content, Content::Composition { composition } if composition == "chapter")
        );
    }
    assert_eq!(scene, original);
}

#[test]
fn root_selection_and_failure_remain_transactional() {
    let scene = fixture();
    let original = scene.clone();
    let edited = apply_edit_operations(
        &scene,
        &request(vec![EditOperation::SetScopedLayerColor {
            id: "shared".into(),
            composition: None,
            color: [0.2, 0.4, 0.6, 1.0],
        }]),
    )
    .unwrap();
    assert_eq!(edited.layers[0].color, [0.2, 0.4, 0.6, 1.0]);
    assert_eq!(edited.compositions, scene.compositions);

    // A later invalid operation must not publish or mutate an earlier valid edit.
    for operation in [
        EditOperation::SetScopedLayerColor {
            id: "missing".into(),
            composition: Some("chapter".into()),
            color: [0.0, 0.0, 0.0, 1.0],
        },
        EditOperation::SetScopedLayerColor {
            id: "shared".into(),
            composition: Some("missing".into()),
            color: [0.0, 0.0, 0.0, 1.0],
        },
        EditOperation::SetScopedLayerColor {
            id: "shared".into(),
            composition: Some("chapter".into()),
            color: [2.0, 0.0, 0.0, 1.0],
        },
    ] {
        let result = apply_edit_operations(
            &scene,
            &request(vec![
                EditOperation::SetScopedLayerColor {
                    id: "shared".into(),
                    composition: None,
                    color: [0.2, 0.4, 0.6, 1.0],
                },
                operation,
            ]),
        );
        assert!(result.is_err());
        assert_eq!(scene, original);
    }
}

#[test]
fn json_operations_parse_and_reject_unknown_fields() {
    let raw = br#"{"version":1,"operations":[{"type":"set_scoped_layer_color","id":"shared","composition":"chapter","color":[0.1,0.2,0.3,1]}]}"#;
    let parsed = parse_edit_request(raw).unwrap();
    assert!(apply_edit_operations(&fixture(), &parsed).is_ok());
    let unknown = br#"{"version":1,"operations":[{"type":"set_scoped_layer_color","id":"shared","color":[0,0,0,1],"ignored":true}]}"#;
    assert!(parse_edit_request(unknown).is_err());
}

#[test]
fn scoped_window_uses_owner_clock_and_rejects_invalid_transaction() {
    let scene = fixture();
    let original = scene.clone();
    let operation = EditOperation::SetScopedLayerWindow {
        id: "shared".into(),
        composition: Some("chapter".into()),
        start_frame: 2,
        end_frame: Some(7),
    };
    let edited = apply_edit_operations(&scene, &request(vec![operation])).unwrap();
    assert_eq!(scene, original);
    assert_eq!(edited.layers, original.layers);
    // Both instances use the same definition and its half-open local clock.
    for (frame, active) in [(1, false), (2, true), (6, true), (7, false)] {
        let evaluated = edited.evaluate_tree(frame).unwrap();
        for instance in &evaluated.layers[1..] {
            assert_eq!(!instance.child.as_ref().unwrap().layers.is_empty(), active);
        }
    }
    let root = apply_edit_operations(
        &scene,
        &request(vec![EditOperation::SetScopedLayerWindow {
            id: "shared".into(),
            composition: None,
            start_frame: 1,
            end_frame: None,
        }]),
    )
    .unwrap();
    assert_eq!(root.layers[0].start_frame, 1);
    assert_eq!(root.compositions, scene.compositions);
    for (id, owner, start, end) in [
        ("missing", Some("chapter"), 1, Some(2)),
        ("shared", Some("missing"), 1, Some(2)),
        ("shared", Some("chapter"), 7, Some(7)),
        ("shared", Some("chapter"), 2, Some(11)),
    ] {
        let result = apply_edit_operations(
            &scene,
            &request(vec![
                EditOperation::SetScopedLayerWindow {
                    id: "shared".into(),
                    composition: None,
                    start_frame: 1,
                    end_frame: None,
                },
                EditOperation::SetScopedLayerWindow {
                    id: id.into(),
                    composition: owner.map(str::to_owned),
                    start_frame: start,
                    end_frame: end,
                },
            ]),
        );
        assert!(result.is_err());
        assert_eq!(scene, original);
    }
    let missing = br#"{"version":1,"operations":[{"type":"set_scoped_layer_window","id":"shared","start_frame":0}]}"#;
    let explicit_null = br#"{"version":1,"operations":[{"type":"set_scoped_layer_window","id":"shared","composition":"chapter","start_frame":2,"end_frame":null}]}"#;
    assert!(parse_edit_request(missing).is_err());
    assert!(apply_edit_operations(&scene, &parse_edit_request(explicit_null).unwrap()).is_ok());

    // A shorter composition must use its own duration rather than the root's.
    let mut shorter = fixture();
    shorter.compositions[0].duration_frames = 6;
    let window = |composition: Option<&str>, end_frame| {
        request(vec![EditOperation::SetScopedLayerWindow {
            id: "shared".into(),
            composition: composition.map(str::to_owned),
            start_frame: 2,
            end_frame,
        }])
    };
    assert!(apply_edit_operations(&shorter, &window(None, Some(7))).is_ok());
    assert!(apply_edit_operations(&shorter, &window(Some("chapter"), Some(7))).is_err());
    let null_ended = apply_edit_operations(&shorter, &window(Some("chapter"), None)).unwrap();
    let child = null_ended.evaluate_tree(5).unwrap();
    assert!(child.layers[1].child.as_ref().unwrap().layers.len() == 1);
    let child = null_ended.evaluate_tree(6).unwrap();
    assert!(child.layers[1].child.is_none());
}

#[test]
fn scoped_content_replacement_edits_shared_content_and_mask_transactionally() {
    let scene = fixture();
    let original = scene.clone();
    let raw = br#"{"version":1,"operations":[
        {"type":"set_scoped_layer_mask","composition":"chapter","id":"shared","mask":{"content":{"type":"circle","radius":2}}},
        {"type":"replace_scoped_layer_content","composition":"chapter","id":"shared","content":{"type":"circle","radius":5}},
        {"type":"replace_scoped_layer_content","composition":"chapter","id":"shared","mask":true,"content":{"type":"rect","width":3,"height":4}}
    ]}"#;
    let edited = apply_edit_operations(&scene, &parse_edit_request(raw).unwrap()).unwrap();
    assert_eq!(scene, original);
    assert_eq!(edited.layers, original.layers);
    // Each instance sees the same edited definition, including the selected mask.
    let evaluated = edited.evaluate_tree(0).unwrap();
    for instance in &evaluated.layers[1..] {
        let layer = instance.child.as_ref().unwrap().layers[0].layer;
        assert!(matches!(layer.content, Content::Circle { radius } if radius == 5.0));
        assert!(
            matches!(layer.mask.as_ref().unwrap().content, Content::Rect { width, height, .. } if width == 3.0 && height == 4.0)
        );
    }
    // Unknown owners, missing masks, bad references and cycles reject the whole edit.
    for bad in [
        br#"{"type":"replace_scoped_layer_content","composition":"missing","id":"shared","content":{"type":"circle","radius":1}}"#.as_slice(),
        br#"{"type":"replace_scoped_layer_content","composition":"chapter","id":"missing","content":{"type":"circle","radius":1}}"#,
        br#"{"type":"replace_scoped_layer_content","composition":"chapter","id":"shared","mask":true,"content":{"type":"circle","radius":1}}"#,
        br#"{"type":"replace_scoped_layer_content","composition":"chapter","id":"shared","content":{"type":"image","asset":"missing","width":4,"height":4}}"#,
        br#"{"type":"replace_scoped_layer_content","composition":"chapter","id":"shared","content":{"type":"composition","composition":"chapter"}}"#,
    ] {
        let operation: serde_json::Value = serde_json::from_slice(bad).unwrap();
        let raw = serde_json::to_vec(&serde_json::json!({"version":1,"operations":[
            {"type":"set_scoped_layer_color","id":"shared","color":[0.1,0.2,0.3,1]}, operation
        ]})).unwrap();
        assert!(apply_edit_operations(&scene, &parse_edit_request(&raw).unwrap()).is_err());
        assert_eq!(scene, original);
    }
    let invalid = br#"{"version":1,"operations":[{"type":"replace_scoped_layer_content","id":"shared","content":{"type":"circle","radius":1},"unexpected":true}]}"#;
    assert!(parse_edit_request(invalid).is_err());
}
