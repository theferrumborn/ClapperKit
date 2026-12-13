use super::*;
use crate::{migrate_to_v7, migrate_to_v8, schema_json_for_version};
use serde_json::{Value, json};

fn fixture_value() -> Value {
    json!({"schema_version":8,"name":"independent rig algebra","width":64,"height":64,
        "fps":{"numerator":60,"denominator":1},"duration_frames":21,"background":[0,0,0,0],"fonts":[],
        "rig":{"bones":[
            {"id":"child","parent":"root","rest":{"x":5,"rotation_degrees":90}},
            {"id":"root","rest":{"x":10,"y":20,"rotation_degrees":90,"scale_x":2}}]},
        "layers":[{"id":"part","content":{"type":"rect","width":1,"height":1},"color":[1,1,1,1],
            "transform":{"x":1},"rig_attachment":{"bone":"child"}}]})
}
fn fixture() -> Scene {
    serde_json::from_value(fixture_value()).unwrap()
}
fn simple() -> Scene {
    let mut value = fixture_value();
    value["rig"] = json!({"bones":[{"id":"root"}]});
    value["layers"][0]["rig_attachment"]["bone"] = "root".into();
    value["layers"][0]["transform"] = json!({});
    serde_json::from_value(value).unwrap()
}
fn state(scene: &Scene, frame: u64) -> EvaluatedRigLayer {
    scene.evaluate_tree(frame).unwrap().layers[0].rig.unwrap()
}
fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-10, "{actual} vs {expected}");
}
fn rejects(scene: &Scene, part: &str) {
    let errors = scene.validate().unwrap_err();
    assert!(
        errors.iter().any(|error| error.message.contains(part)),
        "{errors:?}"
    );
}

#[test]
fn fk_arbitrary_declaration_order_and_true_shear_match_hand_algebra() {
    let scene = fixture();
    scene.validate().unwrap();
    let matrix = state(&scene, 0).source.matrix;
    close(matrix.x, 9.);
    close(matrix.y, 30.);
    close(matrix.a, -1.);
    close(matrix.d, -2.);
    let mut scene = simple();
    scene.rig = Some(
        serde_json::from_value(json!({"bones":[
        {"id":"root","rest":{"scale_x":2}},
        {"id":"child","parent":"root","rest":{"rotation_degrees":45}}]}))
        .unwrap(),
    );
    scene.layers[0].rig_attachment.as_mut().unwrap().bone = "child".into();
    let matrix = state(&scene, 0).source.matrix;
    close(matrix.a, 2f64.sqrt());
    close(matrix.b, 1. / 2f64.sqrt());
    close(matrix.c, -2f64.sqrt());
    close(matrix.d, 1. / 2f64.sqrt());
    close(matrix.a * matrix.c + matrix.b * matrix.d, -1.5);
}

#[test]
fn local_pose_channels_follow_arcs_and_integer_key_endpoints_above_two_to_53() {
    let mut scene = simple();
    scene.layers[0].transform.x = 10.;
    scene.rig.as_mut().unwrap().poses=serde_json::from_value(json!([
        {"id":"a","bones":[]},{"id":"b","bones":[{"bone":"root","delta":{"rotation_degrees":90}}]}])).unwrap();
    scene.rig.as_mut().unwrap().playback.poses = serde_json::from_value(json!([
        {"frame":0,"value":"a"},{"frame":10,"value":"b"}]))
    .unwrap();
    let middle = state(&scene, 5).source.matrix;
    close(middle.x, 10. / 2f64.sqrt());
    close(middle.y, 10. / 2f64.sqrt());
    // The tip stays on the ten-pixel local rotation circle, rather than a matrix-interpolated chord.
    close(middle.x.hypot(middle.y), 10.);
    for frame in [10, 0, 5, 2, 10, 5] {
        assert_eq!(state(&scene, frame), state(&scene, frame));
    }
    let base = (1u64 << 53) + 17;
    scene.duration_frames = base + 3;
    scene.rig.as_mut().unwrap().playback.poses[0].frame = base;
    scene.rig.as_mut().unwrap().playback.poses[1].frame = base + 1;
    close(state(&scene, base).source.matrix.x, 10.);
    close(state(&scene, base + 1).source.matrix.y, 10.);
}

#[test]
fn pose_rotation_is_unwrapped_and_step_expression_selection_is_half_open() {
    let mut scene = simple();
    scene.rig = Some(
        serde_json::from_value(json!({"bones":[{"id":"root"}],
        "poses":[{"id":"a","bones":[{"bone":"root","delta":{"rotation_degrees":350}}]},
            {"id":"b","bones":[{"bone":"root","delta":{"rotation_degrees":370}}]}],
        "expressions":[{"id":"hidden","parts":[{"layer":"part","delta":{"opacity":0}}]},
            {"id":"visible","parts":[]}],
        "playback":{"poses":[{"frame":0,"value":"a"},{"frame":10,"value":"b"}],
            "expressions":[{"frame":0,"value":"hidden","easing":{"type":"step"}},
                {"frame":10,"value":"visible"}]}}))
        .unwrap(),
    );
    close(state(&scene, 5).source.matrix.a, 1.);
    assert_eq!(state(&scene, 9).source.opacity, 0.);
    assert_eq!(state(&scene, 10).source.opacity, 1.);
}

#[test]
fn expression_is_right_composed_and_mask_spaces_are_independent_then_projected() {
    let mut scene = fixture();
    scene.layers[0].transform.opacity = 0.5;
    scene.layers[0].mask = Some(
        serde_json::from_value(json!({"content":{"type":"circle","radius":1},
        "transform":{"x":2,"y":3,"opacity":0.3}}))
        .unwrap(),
    );
    scene.rig.as_mut().unwrap().expressions = serde_json::from_value(json!([
        {"id":"act","parts":[{"layer":"part","delta":{"x":7,"opacity":0.5}}]}]))
    .unwrap();
    scene.rig.as_mut().unwrap().playback.expressions =
        serde_json::from_value(json!([{"frame":0,"value":"act"}])).unwrap();
    let owner = state(&scene, 0);
    close(owner.source.matrix.x, 2.);
    close(owner.source.matrix.y, 30.);
    close(owner.source.opacity, 0.25);
    close(owner.mask.unwrap().matrix.x, 2.);
    close(owner.mask.unwrap().matrix.y, 3.);
    close(owner.mask.unwrap().opacity, 0.3);
    scene.layers[0].rig_attachment.as_mut().unwrap().mask_space = RigMaskSpace::Bone;
    let bone = state(&scene, 0).mask.unwrap();
    close(bone.matrix.x, 8.);
    close(bone.matrix.y, 24.);
    scene.camera = Some(
        serde_json::from_value(json!({"position":[0,0,-1000],"near":1,"far":2000,
        "projection":{"type":"orthographic","pixels_per_unit":2}}))
        .unwrap(),
    );
    let projected = state(&scene, 0);
    close(projected.source.matrix.x, 36.);
    close(projected.source.matrix.y, 92.);
    close(projected.mask.unwrap().matrix.x, 48.);
    close(projected.mask.unwrap().matrix.y, 80.);
}

#[test]
fn rig_clock_is_owner_time_while_part_transform_and_path_keep_local_timeline() {
    let mut scene = simple();
    scene.rig.as_mut().unwrap().poses = serde_json::from_value(json!([
        {"id":"a","bones":[]},{"id":"b","bones":[{"bone":"root","delta":{"x":10}}]}]))
    .unwrap();
    scene.rig.as_mut().unwrap().playback.poses = serde_json::from_value(json!([
        {"frame":0,"value":"a"},{"frame":10,"value":"b"}]))
    .unwrap();
    scene.layers[0].timeline=Some(serde_json::from_value(json!({"stages":[{"mapping":{
        "start_frame":0,"delay_frames":0,"stagger_frames":0,"duration_frames":11,"iterations":2,"direction":"reverse"},"stagger_index":0}]})).unwrap());
    scene.layers[0].animations = serde_json::from_value(json!([{"property":"y","keyframes":[
        {"frame":0,"value":0},{"frame":10,"value":10}]}]))
    .unwrap();
    let first = state(&scene, 0).source.matrix;
    close(first.x, 0.);
    close(first.y, 10.);
    let last = state(&scene, 10).source.matrix;
    close(last.x, 10.);
    close(last.y, 0.);
    scene.layers[0].motion_path = Some(
        serde_json::from_value(json!({"path":{"segments":[
        {"type":"line","start":[0,0],"end":[5,0]}]},"start_frame":0,"end_frame":10}))
        .unwrap(),
    );
    close(state(&scene, 0).source.matrix.x, 5.);
    close(state(&scene, 10).source.matrix.x, 10.);
}

#[test]
fn child_playback_replaces_entire_palette_selection_at_the_mapped_child_clock() {
    let mut definition = serde_json::to_value(simple()).unwrap();
    definition["rig"]["poses"] = json!([
        {"id":"base","bones":[{"bone":"root","delta":{"x":10}}]},
        {"id":"other","bones":[{"bone":"root","delta":{"x":-5}}]}]);
    definition["rig"]["expressions"] =
        json!([{ "id":"hide","parts":[{"layer":"part","delta":{"opacity":0}}]}]);
    definition["rig"]["playback"] =
        json!({"poses":[{"frame":0,"value":"base"}],"expressions":[{"frame":0,"value":"hide"}]});
    let child = json!({"id":"actor","width":64,"height":64,"duration_frames":21,
        "background":[0,0,0,0],"rig":definition["rig"],"layers":definition["layers"]});
    let mut value = fixture_value();
    value.as_object_mut().unwrap().remove("rig");
    value["layers"] = json!([{"id":"instance","color":[1,1,1,0.5],
        "content":{"type":"composition","composition":"actor"},
        "rig_playback":{"poses":[{"frame":0,"value":"other"}],"expressions":[]}}]);
    value["compositions"] = json!([child]);
    let scene: Scene = serde_json::from_value(value).unwrap();
    let tree = scene.evaluate_tree(0).unwrap();
    let state = tree.layers[0].child.as_ref().unwrap().layers[0]
        .rig
        .unwrap();
    close(state.source.matrix.x, -5.);
    close(state.source.opacity, 1.);
}

#[test]
fn finite_intermediate_scales_are_compensated_before_final_raster_domain_admission() {
    let mut scene = simple();
    scene.rig = Some(
        serde_json::from_value(json!({"bones":[
        {"id":"root","rest":{"x":32,"y":32,"scale_x":1e-40,"scale_y":1e-40}},
        {"id":"child","parent":"root","rest":{"scale_x":1e9,"scale_y":1e9}}]}))
        .unwrap(),
    );
    scene.layers[0].rig_attachment.as_mut().unwrap().bone = "child".into();
    scene.layers[0].transform.scale_x = 1e9;
    scene.layers[0].transform.scale_y = 1e9;
    scene.camera = Some(
        serde_json::from_value(json!({"position":[32,32,-0.0001],"near":0.00001,"far":1,
        "zoom":1e9,"projection":{"type":"perspective","focal_length_px":1e9}}))
        .unwrap(),
    );
    let matrix = state(&scene, 0).source.matrix;
    close(matrix.a, 1.);
    close(matrix.d, 1.);
    close(matrix.x, 32.);
    close(matrix.y, 32.);
    // A large intermediate also remains valid when later local scales undo it.
    scene.camera = None;
    scene.layers[0].transform = Transform::default();
    let bones: Vec<_> = (0..10)
        .map(|i| {
            json!({"id":format!("b{i}"),"parent":(i>0).then(||format!("b{}",i-1)),
        "rest":{"scale_x":if i<5 {1e9}else{1e-9},"scale_y":if i<5 {1e9}else{1e-9}}})
        })
        .collect();
    scene.rig = Some(serde_json::from_value(json!({"bones":bones})).unwrap());
    scene.layers[0].rig_attachment.as_mut().unwrap().bone = "b9".into();
    close(state(&scene, 0).source.matrix.a, 1.);
}

#[test]
fn actual_f64_overflow_or_final_domain_collapse_fails_with_frame_and_bone_context() {
    let mut scene = simple();
    let bones: Vec<_> = (0..35)
        .map(|i| {
            json!({"id":format!("b{i}"),"parent":(i>0).then(||format!("b{}",i-1)),
        "rest":{"scale_x":1e9,"scale_y":1e9}})
        })
        .collect();
    scene.rig = Some(serde_json::from_value(json!({"bones":bones})).unwrap());
    scene.layers[0].rig_attachment.as_mut().unwrap().bone = "b34".into();
    scene.validate().unwrap();
    let errors = scene.evaluate_tree(0).unwrap_err();
    assert!(errors[0].message.contains("frame 0") && errors[0].message.contains("nonfinite FK"));
    scene = simple();
    scene.rig.as_mut().unwrap().bones[0].rest.scale_x = 1e-200;
    scene.rig.as_mut().unwrap().bones[0].rest.scale_y = 1e-200;
    assert!(
        scene.evaluate_tree(0).unwrap_err()[0]
            .message
            .contains("determinant")
    );
}

#[test]
fn explicit_zero_ancestry_survives_post_rotation_and_skips_unused_mask_geometry() {
    let mut scene = simple();
    scene.rig.as_mut().unwrap().bones[0].rest.scale_x = 0.;
    scene.rig.as_mut().unwrap().expressions = serde_json::from_value(json!([
        {"id":"turn","parts":[{"layer":"part","delta":{"rotation_degrees":51}}]}]))
    .unwrap();
    scene.rig.as_mut().unwrap().playback.expressions =
        serde_json::from_value(json!([{"frame":0,"value":"turn"}])).unwrap();
    scene.layers[0].mask = Some(
        serde_json::from_value(json!({"content":{"type":"circle","radius":1},
        "transform":{"scale_x":1e-310}}))
        .unwrap(),
    );
    let zero = state(&scene, 0);
    assert!(zero.source.intentional_singular && zero.mask.is_none());
    assert_eq!(
        [
            zero.source.matrix.a,
            zero.source.matrix.b,
            zero.source.matrix.c,
            zero.source.matrix.d
        ],
        [0.; 4]
    );
    scene.rig.as_mut().unwrap().bones[0].rest.scale_x = 1.;
    assert!(scene.evaluate_tree(0).is_err());
}

#[test]
fn camera_common_origin_is_subtracted_before_large_projection_multiplication() {
    let mut scene = simple();
    scene.rig.as_mut().unwrap().bones[0].rest.x = 1e9;
    scene.rig.as_mut().unwrap().bones[0].rest.y = 1e9;
    scene.camera = Some(
        serde_json::from_value(json!({"position":[1e9,1e9,-1],"near":0.1,"far":2,
        "projection":{"type":"orthographic","pixels_per_unit":1e9}}))
        .unwrap(),
    );
    close(state(&scene, 0).source.matrix.x, 32.);
    close(state(&scene, 0).source.matrix.y, 32.);
}

#[test]
fn strict_versions_and_all_new_objects_reject_unknown_fields() {
    for version in 1..=7 {
        for key in ["rig", "rig_attachment", "rig_playback"] {
            for value in [Value::Null, json!({})] {
                let mut wire = fixture_value();
                wire["schema_version"] = version.into();
                wire.as_object_mut().unwrap().remove("rig");
                wire["layers"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("rig_attachment");
                if key == "rig" {
                    wire[key] = value;
                } else {
                    wire["layers"][0][key] = value;
                }
                assert!(
                    serde_json::from_value::<Scene>(wire).is_err(),
                    "version{version}/{key}"
                );
            }
        }
    }
    let mut wire = fixture_value();
    wire["rig"]["poses"] = json!([{ "id":"p","bones":[{"bone":"root","delta":{}}]}]);
    wire["rig"]["expressions"] = json!([{ "id":"e","parts":[{"layer":"part","delta":{}}]}]);
    wire["rig"]["playback"] =
        json!({"poses":[{"frame":0,"value":"p"}],"expressions":[{"frame":0,"value":"e"}]});
    for pointer in [
        "/rig",
        "/rig/bones/0",
        "/rig/bones/0/rest",
        "/rig/poses/0",
        "/rig/poses/0/bones/0",
        "/rig/poses/0/bones/0/delta",
        "/rig/expressions/0",
        "/rig/expressions/0/parts/0",
        "/rig/expressions/0/parts/0/delta",
        "/rig/playback",
        "/rig/playback/poses/0",
        "/layers/0/rig_attachment",
    ] {
        let mut bad = wire.clone();
        bad.pointer_mut(pointer)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert("untrusted".into(), true.into());
        assert!(serde_json::from_value::<Scene>(bad).is_err(), "{pointer}");
    }
    let mut nested = fixture_value();
    nested["schema_version"] = 7.into();
    nested.as_object_mut().unwrap().remove("rig");
    nested["layers"] = json!([]);
    nested["compositions"] = json!([{ "id":"unused","width":1,"height":1,
        "duration_frames":1,"background":[0,0,0,0],"layers":[],"rig":null}]);
    assert!(serde_json::from_value::<Scene>(nested).is_err());
}

#[test]
fn invalid_local_references_cycles_duplicates_and_playback_are_rejected() {
    let mut scene = fixture();
    scene.rig.as_mut().unwrap().bones[1].parent = Some("child".into());
    rejects(&scene, "cyclic");
    scene = fixture();
    scene.rig.as_mut().unwrap().bones[0].parent = Some("missing".into());
    rejects(&scene, "unknown parent");
    scene = fixture();
    scene.rig.as_mut().unwrap().bones[1].id = "child".into();
    rejects(&scene, "duplicate bone");
    scene = fixture();
    scene.layers[0].rig_attachment.as_mut().unwrap().bone = "missing".into();
    rejects(&scene, "known owner");
    scene = fixture();
    scene.layers[0].rig_playback = Some(RigPlayback::default());
    rejects(&scene, "composition");
    scene = fixture();
    scene.rig.as_mut().unwrap().playback.poses = vec![NamedKeyframe {
        frame: 0,
        value: "missing".into(),
        easing: Easing::Linear,
    }];
    rejects(&scene, "unknown named");
    scene = fixture();
    scene.rig.as_mut().unwrap().expressions = serde_json::from_value(json!([
        {"id":"bad","parts":[{"layer":"missing","delta":{}}]}]))
    .unwrap();
    rejects(&scene, "unknown/repeated expression");
    scene = fixture();
    scene.rig.as_mut().unwrap().bones[0].rest.x = f64::NAN;
    rejects(&scene, "finite rest");
    scene = fixture();
    scene.schema_version = 7;
    rejects(&scene, "requires schema v8");
}

#[test]
fn rig_depth_declared_unused_bones_and_occurrence_weighted_work_are_bounded() {
    let mut scene = simple();
    let limits = ResourceLimits {
        max_rig_depth: 1,
        ..Default::default()
    };
    scene.rig = fixture().rig;
    assert!(scene.validate_with_limits(&limits).is_err());
    let limits = ResourceLimits {
        max_total_rig_bones: 1,
        ..Default::default()
    };
    assert!(scene.validate_with_limits(&limits).is_err());
    let bones: Vec<_> = (0..256).map(|i| json!({"id":format!("b{i}")})).collect();
    let child = json!({"id":"actor","width":1,"height":1,"duration_frames":21,"background":[0,0,0,0],"layers":[],"rig":{"bones":bones}});
    let mut wire = fixture_value();
    wire.as_object_mut().unwrap().remove("rig");
    wire["width"] = 1.into();
    wire["height"] = 1.into();
    wire["compositions"] = json!([child]);
    wire["layers"] = Value::Array(
        (0..256)
            .map(|i| {
                json!({"id":format!("i{i}"),"color":[1,1,1,1],
        "content":{"type":"composition","composition":"actor"}})
            })
            .collect(),
    );
    let mut scene: Scene = serde_json::from_value(wire).unwrap();
    scene.validate().unwrap();
    assert_eq!(scene.evaluate_tree(0).unwrap().layers.len(), 256);
    let mut extra = scene.layers[0].clone();
    extra.id = "extra".into();
    scene.layers.push(extra);
    rejects(&scene, "expanded rig work");
}

#[test]
fn migrations_preserve_legacy_fields_and_frozen_schemas_and_empty_rigs_add_no_state() {
    let mut old = simple();
    old.rig = None;
    old.layers[0].rig_attachment = None;
    old.schema_version = 7;
    let upgraded = migrate_to_v8(&old).unwrap();
    assert!(upgraded.rig.is_none());
    assert_eq!(upgraded.layers, old.layers);
    assert!(migrate_to_v7(&upgraded).is_err());
    assert!(upgraded.evaluate_tree(0).unwrap().layers[0].rig.is_none());
    for version in 1..=7 {
        let source = std::fs::read_to_string(format!(
            "{}/../../schema/scene-v{version}.schema.json",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        let frozen: Value = serde_json::from_str(&source).unwrap();
        assert_eq!(schema_json_for_version(version).unwrap(), frozen);
        assert!(frozen["properties"].get("rig").is_none());
    }
    let schema = schema_json_for_version(8).unwrap();
    assert_eq!(schema["properties"]["schema_version"]["const"], 8);
    assert_eq!(schema["$defs"]["Rig"]["additionalProperties"], false);
    assert!(schema["$defs"].get("Affine2D").is_none());
}

#[test]
fn subnormal_named_scales_do_not_become_intentional_zero_by_weighting_underflow() {
    let tiny = f64::from_bits(1);
    let mut scene = simple();
    scene.rig.as_mut().unwrap().poses = vec![
        NamedPose {
            id: "a".into(),
            bones: vec![PoseBone {
                bone: "root".into(),
                delta: BoneTransform {
                    scale_x: tiny,
                    ..Default::default()
                },
            }],
        },
        NamedPose {
            id: "b".into(),
            bones: vec![PoseBone {
                bone: "root".into(),
                delta: BoneTransform {
                    scale_x: tiny,
                    ..Default::default()
                },
            }],
        },
    ];
    scene.rig.as_mut().unwrap().playback.poses = serde_json::from_value(json!([
        {"frame":0,"value":"a"},{"frame":2,"value":"b"}]))
    .unwrap();
    for frame in [0, 1, 2] {
        assert!(
            scene.evaluate_tree(frame).is_err(),
            "frame{frame} must not silently turn transparent"
        );
    }
    let rig = scene.rig.as_mut().unwrap();
    rig.playback.poses.clear();
    rig.expressions = vec![
        NamedExpression {
            id: "a".into(),
            parts: vec![ExpressionPart {
                layer: "part".into(),
                delta: Transform {
                    scale_x: tiny,
                    ..Default::default()
                },
            }],
        },
        NamedExpression {
            id: "b".into(),
            parts: vec![ExpressionPart {
                layer: "part".into(),
                delta: Transform {
                    scale_x: tiny,
                    ..Default::default()
                },
            }],
        },
    ];
    rig.playback.expressions =
        serde_json::from_value(json!([{"frame":0,"value":"a"},{"frame":2,"value":"b"}])).unwrap();
    for frame in [0, 1, 2] {
        assert!(scene.evaluate_tree(frame).is_err());
    }
    // A genuine sampled crossing is still an intentional zero; an unrepresentable nonzero is an error.
    let a = BoneTransform {
        scale_x: tiny,
        ..Default::default()
    };
    let b = BoneTransform {
        scale_x: -tiny,
        ..Default::default()
    };
    assert!(a.mix(b, 0.25).is_err());
    assert_eq!(a.mix(b, 0.5).unwrap().scale_x, 0.);
}

#[test]
fn raster_rank_collapse_is_rejected_by_tree_evaluation_before_any_cache_lookup() {
    let mut scene = simple();
    scene.rig = Some(
        serde_json::from_value(json!({"bones":[
        {"id":"root","rest":{"rotation_degrees":45,"scale_x":1e8}},
        {"id":"child","parent":"root","rest":{"rotation_degrees":45}}]}))
        .unwrap(),
    );
    scene.layers[0].rig_attachment.as_mut().unwrap().bone = "child".into();
    scene.validate().unwrap();
    let errors = scene.evaluate_tree(0).unwrap_err();
    assert!(errors[0].message.contains("f32 raster") && errors[0].message.contains("frame 0"));
}

#[test]
fn per_tree_motion_path_preparation_reuses_declared_objects_and_has_a_separate_bound() {
    let motion: crate::MotionPathAnimation = serde_json::from_value(json!({"path":{"segments":[
        {"type":"line","start":[0,0],"end":[5,0]}]},"start_frame":0,"end_frame":10}))
    .unwrap();
    let paths = vec![motion; 65];
    let mut context = RigEvaluationContext::default();
    let first = context.path(&paths[0], "part", 0).unwrap();
    let bytes = context.path_bytes;
    for frame in 0..100 {
        let hit = context
            .path(&paths[0], "repeated-definition", frame)
            .unwrap();
        assert!(Arc::ptr_eq(&first, &hit));
    }
    assert_eq!(context.paths.len(), 1);
    assert_eq!(context.path_bytes, bytes);
    for path in &paths[1..64] {
        context.path(path, "other-declared-path", 0).unwrap();
    }
    assert!(
        context
            .path(&paths[64], "capacity", 0)
            .unwrap_err()
            .message
            .contains("resource budget")
    );
}

#[test]
fn expired_child_keeps_legacy_transparency_without_baking_irrelevant_placement() {
    let mut wire = serde_json::to_value(simple()).unwrap();
    wire["layers"][0]["content"] = json!({"type":"composition","composition":"short"});
    wire["layers"][0]["transform"] = json!({"scale_x":1e-300});
    wire["compositions"] = json!([{ "id":"short","width":1,"height":1,"duration_frames":1,
        "background":[0,0,0,0],"layers":[]}]);
    let scene: Scene = serde_json::from_value(wire).unwrap();
    scene.validate().unwrap();
    assert!(scene.evaluate_tree(0).is_err());
    let ended = scene.evaluate_tree(2).unwrap();
    assert_eq!(ended.layers.len(), 1);
    assert!(ended.layers[0].child.is_none() && ended.layers[0].rig.is_none());
}

#[test]
fn scene34_anchors_apply_before_rig_projection_and_expression_blending() {
    let mut scene = simple();
    scene.schema_version = 34;
    scene.layers[0].transform = Transform {
        x: 10.,
        y: 20.,
        rotation_degrees: 90.,
        anchor: Some([2., 3.]),
        ..Default::default()
    };
    scene.layers[0].mask = Some(
        serde_json::from_value(json!({
            "content":{"type":"circle","radius":1},
            "transform":{"x":4,"y":5,"rotation_degrees":90,"anchor":[1,2]}
        }))
        .unwrap(),
    );
    let rig = scene.rig.as_mut().unwrap();
    rig.expressions = serde_json::from_value(json!([
        {"id":"a","parts":[{"layer":"part","delta":{"rotation_degrees":0,"anchor":[1,2]}}]},
        {"id":"b","parts":[{"layer":"part","delta":{"rotation_degrees":90,"anchor":[1,2]}}]}
    ]))
    .unwrap();
    rig.playback.expressions = serde_json::from_value(json!([
        {"frame":0,"value":"a"},{"frame":10,"value":"b"}
    ]))
    .unwrap();
    scene.validate().unwrap();

    // The expression pivot remains fixed as its angle interpolates, then the layer rotates it.
    for frame in [0, 5, 10] {
        let evaluated = state(&scene, frame);
        let point = evaluated.source.matrix.point(1., 2.);
        close(point[0], 13.);
        close(point[1], 22.);
        let mask = evaluated.mask.unwrap().matrix.point(1., 2.);
        close(mask[0], 5.);
        close(mask[1], 7.);
    }

    // An omitted expression pivot interpolates from the historical local origin.
    scene.rig.as_mut().unwrap().expressions[0].parts[0]
        .delta
        .anchor = None;
    let matrix = state(&scene, 5).source.matrix;
    let point = matrix.point(0.5, 1.);
    close(point[0], 14.);
    close(point[1], 21.5);

    scene.rig.as_mut().unwrap().expressions[0].parts[0]
        .delta
        .anchor = Some([f64::NAN, 0.]);
    assert!(scene.validate().is_err());
    scene.rig.as_mut().unwrap().expressions[0].parts[0]
        .delta
        .anchor = Some([1., 2.]);
    scene.schema_version = 33;
    assert!(scene.validate().is_err());
}
