use super::*;
use serde_json::{Value, json};

fn layer(id: &str) -> Value {
    json!({"id":id,"content":{"type":"rect","width":4,"height":4},"color":[1,1,1,1]})
}
fn value() -> Value {
    json!({"schema_version":10,"name":"fractional scene contracts","width":16,"height":16,
    "fps":{"numerator":60,"denominator":1},"duration_frames":5,"background":[0,0,0,0],"fonts":[],"layers":[layer("part")]})
}
fn scene() -> Scene {
    serde_json::from_value(value()).unwrap()
}
fn temporal(samples: u8, n: u32, d: u32) -> Value {
    json!({"temporal":{"type":"motion_blur","samples":samples,"shutter":{"numerator":n,"denominator":d}}})
}
fn at(whole: u64, n: u32, d: u32) -> FrameSample {
    FrameSample::new(whole, n, d).unwrap()
}
fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-10, "{a} vs {b}");
}
fn keys(a: f64, b: f64) -> Value {
    json!([{"frame":0,"value":a},{"frame":2,"value":b}])
}

#[test]
fn shutter_midpoints_are_exact_signed_clamped_and_canonical() {
    let mut wire = value();
    wire["output"] = temporal(4, 1, 1);
    let scene: Scene = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(
        scene.exposure_plan(3).unwrap().samples,
        vec![at(2, 5, 8), at(2, 7, 8), at(3, 1, 8), at(3, 3, 8)]
    );
    assert_eq!(
        scene.exposure_plan(0).unwrap().samples,
        vec![at(0, 0, 1), at(0, 0, 1), at(0, 1, 8), at(0, 3, 8)]
    );
    assert_eq!(
        scene.exposure_plan(4).unwrap().samples,
        vec![at(3, 5, 8), at(3, 7, 8), at(4, 0, 1), at(4, 0, 1)]
    );
    wire["duration_frames"] = 1.into();
    let single: Scene = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(
        single.exposure_plan(0).unwrap().samples,
        vec![FrameSample::integer(0); 4]
    );
    wire["duration_frames"] = u64::MAX.into();
    let long: Scene = serde_json::from_value(wire).unwrap();
    let last = u64::MAX - 1;
    assert_eq!(
        long.exposure_plan(last).unwrap().samples,
        vec![
            at(last - 1, 5, 8),
            at(last - 1, 7, 8),
            at(last, 0, 1),
            at(last, 0, 1)
        ]
    );
    assert!(long.exposure_plan(u64::MAX).is_err());
}

#[test]
fn zero_width_is_one_integral_sample_and_forged_exposure_plans_fail() {
    let mut scene = scene();
    let absent = scene.exposure_plan(2).unwrap();
    scene.output = Some(serde_json::from_value(temporal(16, 0, 1024)).unwrap());
    assert_eq!(scene.exposure_plan(2).unwrap(), absent);
    assert!(!absent.enabled);
    let mut invalid = absent.clone();
    invalid.samples[0] = at(2, 1, 2);
    assert!(scene.evaluate_exposure(&invalid).is_err());
    scene.output = Some(serde_json::from_value(temporal(4, 1, 2)).unwrap());
    let a = scene.exposure_plan(2).unwrap();
    scene.output = Some(serde_json::from_value(temporal(4, 2, 4)).unwrap());
    assert_eq!(a, scene.exposure_plan(2).unwrap());
}

#[test]
fn temporal_presence_is_strict_and_never_sneaks_into_frozen_versions() {
    for version in 1..=9 {
        for setting in [
            Value::Null,
            json!({"type":"motion_blur","samples":2,"shutter":{"numerator":0,"denominator":1}}),
        ] {
            let mut wire = value();
            wire["schema_version"] = version.into();
            wire["output"] = json!({"temporal":setting});
            assert!(
                serde_json::from_value::<Scene>(wire).is_err(),
                "version{version}"
            );
        }
    }
    for replacement in [
        json!({"type":"motion_blur","samples":2,"shutter":{"numerator":1,"denominator":1},"extra":0}),
        json!({"type":"motion_blur","samples":2,"shutter":{"numerator":1,"denominator":1,"extra":0}}),
        json!({"type":"motion_blur","samples":2,"shutter":{"numerator":1,"denominator":1},"boundary":"repeat"}),
    ] {
        let mut wire = value();
        wire["output"] = json!({"temporal":replacement});
        assert!(serde_json::from_value::<Scene>(wire).is_err());
    }
    let mut wire = value();
    wire["compositions"] = json!([{"id":"child","width":4,"height":4,"duration_frames":5,"background":[0,0,0,0],"layers":[],"output":null}]);
    assert!(serde_json::from_value::<Scene>(wire).is_err());
}

#[test]
fn shutter_parameters_validate_even_when_width_zero_and_migration_is_non_enabling() {
    for (samples, n, d) in [
        (0, 0, 1),
        (1, 0, 1),
        (17, 1, 1),
        (2, 1, 0),
        (2, 1, 1025),
        (2, 2, 1),
    ] {
        let mut wire = value();
        wire["output"] = temporal(samples, n, d);
        let scene: Scene = serde_json::from_value(wire).unwrap();
        assert!(scene.validate().is_err());
        assert!(scene.exposure_plan(0).is_err());
    }
    let mut old = scene();
    old.schema_version = 9;
    let next = migrate_to_v10(&old).unwrap();
    assert!(next.output.is_none());
    assert_eq!(next.schema_version, 10);
    assert_eq!(migrate_to_v10(&next).unwrap(), next);
    for migrate in [
        migrate_to_v2,
        migrate_to_v3,
        migrate_to_v4,
        migrate_to_v5,
        migrate_to_v6,
        migrate_to_v7,
        migrate_to_v8,
        migrate_to_v9,
    ] {
        assert!(migrate(&next).is_err());
    }
    old.output = Some(serde_json::from_value(temporal(2, 0, 1)).unwrap());
    assert!(
        old.validate()
            .unwrap_err()
            .iter()
            .any(|e| e.path == "output.temporal")
    );
}

#[test]
fn fractional_tracks_keep_source_local_and_mask_owner_clocks_distinct() {
    let mut wire = value();
    wire["layers"][0]["timeline"] = json!({"stages":[{"mapping":{"start_frame":0,"delay_frames":0,"stagger_frames":0,"duration_frames":5,"iterations":1,"direction":"reverse"},"stagger_index":0}]});
    wire["layers"][0]["animations"] = json!([
        {"property":"x","keyframes":[{"frame":0,"value":0},{"frame":4,"value":8}]},
        {"property":"y","keyframes":[{"frame":0,"value":2},{"frame":4,"value":10}]},
        {"property":"scale_x","keyframes":[{"frame":0,"value":1},{"frame":4,"value":3}]},
        {"property":"scale_y","keyframes":[{"frame":0,"value":2},{"frame":4,"value":4}]},
        {"property":"rotation_degrees","keyframes":[{"frame":0,"value":0},{"frame":4,"value":80}]},
        {"property":"opacity","keyframes":[{"frame":0,"value":0},{"frame":4,"value":1}]}]);
    wire["layers"][0]["mask"] = json!({"content":{"type":"circle","radius":2},"animations":[{"property":"x","keyframes":[{"frame":0,"value":0},{"frame":4,"value":8}]}]});
    let scene: Scene = serde_json::from_value(wire).unwrap();
    let sample = at(0, 1, 2);
    let layer = &scene.layers[0];
    let transform = layer.evaluated_transform_sample(sample);
    assert_eq!(layer.local_sample(sample), Some(at(3, 1, 2)));
    close(transform.x, 7.);
    close(transform.y, 9.);
    close(transform.scale_x, 2.75);
    close(transform.scale_y, 3.75);
    close(transform.rotation_degrees, 70.);
    close(transform.opacity, 0.875);
    close(
        layer
            .mask
            .as_ref()
            .unwrap()
            .evaluated_transform_sample(sample)
            .x,
        1.,
    );
    assert_eq!(
        layer.local_sample(at(4, 1, 2)),
        Some(FrameSample::integer(0))
    );
}

#[test]
fn nested_sample_mapping_windows_and_child_expiry_do_not_floor_or_clamp_children() {
    let mut wire = value();
    wire["layers"] = json!([
        {"id":"before","content":{"type":"circle","radius":1},"color":[1,1,1,1],"end_frame":1},
        {"id":"after","content":{"type":"circle","radius":1},"color":[1,1,1,1],"start_frame":1},
        {"id":"child","content":{"type":"composition","composition":"child"},"color":[1,1,1,1],"start_frame":2}]);
    wire["compositions"] = json!([{"id":"child","width":4,"height":4,"duration_frames":2,"background":[0,0,0,0],"layers":[layer("leaf")]}]);
    let scene: Scene = serde_json::from_value(wire).unwrap();
    assert_eq!(
        scene
            .evaluate_tree_sample(at(0, 1, 2))
            .unwrap()
            .layers
            .iter()
            .map(|l| l.index)
            .collect::<Vec<_>>(),
        vec![0]
    );
    assert_eq!(
        scene
            .evaluate_tree_sample(at(1, 0, 1))
            .unwrap()
            .layers
            .iter()
            .map(|l| l.index)
            .collect::<Vec<_>>(),
        vec![1]
    );
    let tree = scene.evaluate_tree_sample(at(2, 1, 2)).unwrap();
    assert_eq!(tree.layers[1].child.as_ref().unwrap().frame, at(0, 1, 2));
    let tree = scene.evaluate_tree_sample(at(3, 3, 4)).unwrap();
    assert_eq!(tree.layers[1].child.as_ref().unwrap().frame, at(1, 3, 4));
    let tree = scene.evaluate_tree_sample(at(4, 0, 1)).unwrap();
    assert!(tree.layers[1].child.is_none());
}

#[test]
fn fractional_named_rig_pose_rotates_on_arc_and_expression_alpha_is_sampled() {
    let mut wire = value();
    wire["rig"] = json!({"bones":[{"id":"root"}],"poses":[{"id":"a","bones":[]},{"id":"b","bones":[{"bone":"root","delta":{"rotation_degrees":90}}]}],
        "expressions":[{"id":"a","parts":[{"layer":"part","delta":{"opacity":0.2}}]},{"id":"b","parts":[{"layer":"part","delta":{"opacity":1}}]}],
        "playback":{"poses":[{"frame":0,"value":"a"},{"frame":2,"value":"b"}],"expressions":[{"frame":0,"value":"a"},{"frame":2,"value":"b"}]}});
    wire["layers"][0]["transform"] = json!({"x":8});
    wire["layers"][0]["rig_attachment"] = json!({"bone":"root","mask_space":"owner"});
    wire["layers"][0]["mask"] = json!({"content":{"type":"circle","radius":2},"transform":{"x":2}});
    let scene: Scene = serde_json::from_value(wire).unwrap();
    let state = scene.evaluate_tree_sample(at(0, 1, 2)).unwrap().layers[0]
        .rig
        .unwrap();
    let angle = 22.5_f64.to_radians();
    close(state.source.matrix.x, 8. * angle.cos());
    close(state.source.matrix.y, 8. * angle.sin());
    close(state.source.opacity, 0.4);
    close(state.mask.unwrap().matrix.x, 2.);
    close(state.mask.unwrap().matrix.y, 0.);
}

#[test]
fn fractional_camera_tracks_depth_sort_and_clipping_are_sampled_before_children() {
    let mut wire = value();
    wire["camera"] = json!({"position":[0,0,-1],"projection":{"type":"orthographic","pixels_per_unit":2},"near":0.01,"far":100,"order":"depth",
        "animations":[{"property":"x","keyframes":keys(0.,8.)},{"property":"zoom","keyframes":keys(1.,3.)},{"property":"roll_degrees","keyframes":keys(0.,40.)}]});
    wire["layers"][0]["depth"] = json!({"keyframes":keys(0.,8.)});
    let mut other = layer("other");
    other["depth"] = json!({"z":3});
    wire["layers"].as_array_mut().unwrap().push(other);
    let mut scene: Scene = serde_json::from_value(wire).unwrap();
    let tree = scene.evaluate_tree_sample(at(0, 1, 2)).unwrap();
    assert_eq!(
        tree.layers.iter().map(|l| l.index).collect::<Vec<_>>(),
        vec![1, 0]
    );
    let projection = tree.layers[1].projection.unwrap();
    close(projection.scale, 3.);
    close(projection.camera_xy[0], 2.);
    close(projection.roll_degrees, 10.);
    assert_eq!(
        scene
            .evaluate_tree_sample(at(1, 0, 1))
            .unwrap()
            .layers
            .iter()
            .map(|l| l.index)
            .collect::<Vec<_>>(),
        vec![0, 1]
    );
    scene.camera.as_mut().unwrap().far = 2.5;
    assert_eq!(
        scene
            .evaluate_tree_sample(at(0, 1, 4))
            .unwrap()
            .layers
            .len(),
        1
    );
    assert!(
        scene
            .evaluate_tree_sample(at(0, 1, 2))
            .unwrap()
            .layers
            .is_empty()
    );
}

#[test]
fn fractional_vector_liquid_and_motion_path_states_preserve_high_absolute_time() {
    let mut shape:VectorShape=serde_json::from_value(json!({"source":{"type":"inline","path":{"commands":[{"type":"move","to":[0,0]},{"type":"line","to":[4,0]}]}},"fill":false,"stroke":{"width":1},
        "reveal":{"keyframes":[{"frame":0,"range":{"start":0,"end":0}},{"frame":2,"range":{"start":0.5,"end":1}}]},
        "morph":{"target":{"type":"inline","path":{"commands":[{"type":"move","to":[0,0]},{"type":"line","to":[8,0]}]}},"keyframes":[{"frame":0,"progress":0},{"frame":2,"progress":1}]}})).unwrap();
    close(shape.reveal_at_sample(at(0, 1, 2)).start, 0.125);
    close(shape.reveal_at_sample(at(0, 1, 2)).end, 0.25);
    close(shape.morph_at_sample(at(0, 1, 2)), 0.25);
    let base = (1_u64 << 53) + 17;
    for key in &mut shape.reveal.as_mut().unwrap().keyframes {
        key.frame += base;
    }
    for key in &mut shape.morph.as_mut().unwrap().keyframes {
        key.frame += base;
    }
    close(shape.morph_at_sample(at(base, 1, 2)), 0.25);
    let mut wire = value();
    wire["rig"] = json!({"bones":[{"id":"root"}]});
    wire["layers"][0]["content"] = json!({"type":"liquid_field","field":{"blobs":[{"center":[0,0],"radius":2,"animations":[{"property":"x","keyframes":keys(0.,8.)}]}],"smoothness":0,"soft_edge":0}});
    wire["layers"][0]["motion_path"] = json!({"path":{"segments":[{"type":"line","start":[0,0],"end":[8,0]}]},"start_frame":0,"end_frame":2});
    let scene: Scene = serde_json::from_value(wire).unwrap();
    let tree = scene.evaluate_tree_sample(at(0, 1, 2)).unwrap();
    close(tree.layers[0].rig.unwrap().source.matrix.x, 2.);
    assert_eq!(
        tree.layers[0].liquid.as_ref().unwrap().blobs[0].center,
        [2., 0.]
    );
}

#[test]
fn invalid_noncenter_liquid_sample_fails_whole_exposure_but_collapsed_sources_stay_lazy() {
    let mut wire = value();
    wire["output"] = temporal(4, 1, 1);
    wire["layers"][0]["content"] = json!({"type":"liquid_field","field":{"blobs":[{"center":[0,0],"radius":1,"animations":[{"property":"radius","keyframes":[{"frame":0,"value":1,"easing":{"type":"elastic"}},{"frame":1,"value":0.01}]}]}],"smoothness":0,"soft_edge":0}});
    let mut scene: Scene = serde_json::from_value(wire).unwrap();
    scene.evaluate_tree(0).unwrap();
    let plan = scene.exposure_plan(0).unwrap();
    assert!(
        scene
            .evaluate_exposure(&plan)
            .unwrap_err()
            .iter()
            .any(|e| e.path.ends_with("radius"))
    );
    scene.layers[0].transform.scale_x = 0.;
    assert!(
        scene
            .evaluate_exposure(&scene.exposure_plan(0).unwrap())
            .unwrap()
            .iter()
            .all(|tree| tree.layers[0].liquid.is_none())
    );
}

#[test]
fn exposure_admission_multiplies_filter_liquid_rig_pixel_and_occurrence_work() {
    let mut scene = scene();
    scene.layers[0].effects = vec![Effect::Blur { sigma: 1. }];
    let limits = ResourceLimits {
        max_filter_work: 14 * 16 * 16,
        ..Default::default()
    };
    scene.validate_with_limits(&limits).unwrap();
    scene.output = Some(serde_json::from_value(temporal(2, 1, 1)).unwrap());
    assert!(scene.validate_with_limits(&limits).is_err());
    scene.layers[0].effects.clear();
    scene.output = None;
    let limits = ResourceLimits {
        max_composition_pixels: 512,
        ..Default::default()
    };
    scene.validate_with_limits(&limits).unwrap();
    scene.output = Some(serde_json::from_value(temporal(2, 1, 1)).unwrap());
    assert!(scene.validate_with_limits(&limits).is_err());
    let limits = ResourceLimits {
        max_expanded_layers: 1,
        ..Default::default()
    };
    assert!(scene.validate_with_limits(&limits).is_err());
    scene.output = None;
    scene.rig = Some(serde_json::from_value(json!({"bones":[{"id":"root"}]})).unwrap());
    let limits = ResourceLimits {
        max_rig_work: 2,
        ..Default::default()
    };
    scene.validate_with_limits(&limits).unwrap();
    scene.output = Some(serde_json::from_value(temporal(2, 1, 1)).unwrap());
    assert!(scene.validate_with_limits(&limits).is_err());
    scene.output = None;
    scene.rig = None;
    scene.layers[0].content=serde_json::from_value(json!({"type":"liquid_field","field":{"blobs":[{"center":[0,0],"radius":2}],"smoothness":0,"soft_edge":0}})).unwrap();
    let limits = ResourceLimits {
        max_liquid_work: 1024,
        ..Default::default()
    };
    scene.validate_with_limits(&limits).unwrap();
    scene.output = Some(serde_json::from_value(temporal(2, 1, 1)).unwrap());
    assert!(scene.validate_with_limits(&limits).is_err());
    scene.output = Some(serde_json::from_value(temporal(16, 0, 1)).unwrap());
    scene.validate_with_limits(&limits).unwrap();
}

#[test]
fn unused_definition_work_multiplies_without_multiplying_peak_surface_storage() {
    let mut wire = value();
    let mut filtered = layer("filtered");
    filtered["effects"] = json!([{"type":"blur","sigma":1}]);
    wire["compositions"] = json!([{"id":"unused","width":16,"height":16,"duration_frames":5,"background":[0,0,0,0],"layers":[filtered]}]);
    let mut scene: Scene = serde_json::from_value(wire).unwrap();
    let limits = ResourceLimits {
        max_filter_work: 14 * 16 * 16,
        max_nested_surface_bytes: 16 * 16 * 80,
        ..Default::default()
    };
    scene.validate_with_limits(&limits).unwrap();
    scene.output = Some(serde_json::from_value(temporal(2, 1, 1)).unwrap());
    assert!(
        scene
            .validate_with_limits(&limits)
            .unwrap_err()
            .iter()
            .any(|e| e.message.contains("definition subtree"))
    );
    scene.compositions[0].layers[0].effects.clear();
    scene.validate_with_limits(&limits).unwrap();
}

#[test]
fn nearby_fractional_pose_camera_and_liquid_keys_above_two_to_53_and_near_u64_max_are_distinct() {
    for base in [(1_u64 << 53) + 17, u64::MAX - 5] {
        let mut wire = value();
        wire["duration_frames"] = (base + 5).into();
        let high_keys =
            |a: f64, b: f64| json!([{"frame":base,"value":a},{"frame":base+2,"value":b}]);
        wire["rig"] = json!({"bones":[{"id":"root"}],"poses":[{"id":"a","bones":[]},{"id":"b","bones":[{"bone":"root","delta":{"rotation_degrees":90}}]}],
            "playback":{"poses":[{"frame":base,"value":"a"},{"frame":base+2,"value":"b"}]}});
        wire["camera"] = json!({"position":[0,0,-1],"projection":{"type":"orthographic","pixels_per_unit":1},"near":0.01,"far":10,
            "animations":[{"property":"x","keyframes":high_keys(0.,8.)}]});
        wire["layers"][0]["transform"] = json!({"x":8});
        wire["layers"][0]["rig_attachment"] = json!({"bone":"root"});
        wire["layers"][0]["content"] = json!({"type":"liquid_field","field":{"blobs":[{"center":[0,0],"radius":2,"animations":[{"property":"x","keyframes":high_keys(0.,8.)}]}],"smoothness":0,"soft_edge":0}});
        let scene: Scene = serde_json::from_value(wire).unwrap();
        let tree = scene.evaluate_tree_sample(at(base, 1, 2)).unwrap();
        let source = tree.layers[0].rig.unwrap().source;
        close(source.matrix.x, 8. + 8. * 22.5_f64.to_radians().cos() - 2.);
        close(source.matrix.y, 8. + 8. * 22.5_f64.to_radians().sin());
        assert_eq!(
            tree.layers[0].liquid.as_ref().unwrap().blobs[0].center,
            [2., 0.]
        );
        assert_ne!(
            source,
            scene.evaluate_tree(base).unwrap().layers[0]
                .rig
                .unwrap()
                .source
        );
    }
}

#[test]
fn step_palettes_reveals_morphs_and_paths_do_not_jump_early_on_wide_intervals() {
    let mut wire = value();
    wire["duration_frames"] = u64::MAX.into();
    wire["rig"] = json!({"bones":[{"id":"root"}],"poses":[{"id":"a","bones":[]},{"id":"b","bones":[{"bone":"root","delta":{"x":20}}]}],
        "playback":{"poses":[{"frame":0,"value":"a","easing":{"type":"step"}},{"frame":u64::MAX,"value":"b"}]}});
    wire["layers"][0]["rig_attachment"] = json!({"bone":"root"});
    let scene: Scene = serde_json::from_value(wire).unwrap();
    close(
        scene.evaluate_tree(u64::MAX - 1).unwrap().layers[0]
            .rig
            .unwrap()
            .source
            .matrix
            .x,
        0.,
    );
    close(
        scene
            .evaluate_tree_sample(at(u64::MAX - 1, 1, 2))
            .unwrap()
            .layers[0]
            .rig
            .unwrap()
            .source
            .matrix
            .x,
        0.,
    );
    let path:MotionPathAnimation=serde_json::from_value(json!({"path":{"segments":[{"type":"line","start":[0,0],"end":[8,0]}]},"start_frame":0,"end_frame":u64::MAX,"easing":{"type":"step"}})).unwrap();
    assert_eq!(path.progress(u64::MAX - 1), 0.);
    assert_eq!(path.progress_sample(at(u64::MAX - 1, 1, 2)), 0.);
    assert_eq!(path.progress(u64::MAX), 1.);
    let shape:VectorShape=serde_json::from_value(json!({"source":{"type":"inline","path":{"commands":[{"type":"move","to":[0,0]},{"type":"line","to":[4,0]}]}},"fill":false,"stroke":{"width":1},
        "reveal":{"keyframes":[{"frame":0,"range":{"start":0,"end":0},"easing":{"type":"step"}},{"frame":u64::MAX,"range":{"start":0,"end":1}}]},
        "morph":{"target":{"type":"inline","path":{"commands":[{"type":"move","to":[0,0]},{"type":"line","to":[8,0]}]}},"keyframes":[{"frame":0,"progress":0,"easing":{"type":"step"}},{"frame":u64::MAX,"progress":1}]}})).unwrap();
    assert_eq!(shape.reveal_at(u64::MAX - 1).end, 0.);
    assert_eq!(shape.morph_at(u64::MAX - 1), 0.);
    assert_eq!(shape.reveal_at_sample(at(u64::MAX - 1, 1, 2)).end, 0.);
    assert_eq!(shape.morph_at_sample(at(u64::MAX - 1, 1, 2)), 0.);
    assert_eq!(shape.reveal_at(u64::MAX).end, 1.);
    assert_eq!(shape.morph_at(u64::MAX), 1.);
}

#[test]
fn exposure_admission_multiplies_vector_and_particle_visits_too() {
    let mut scene = scene();
    scene.layers[0].content=serde_json::from_value(json!({"type":"vector","shape":{"source":{"type":"inline","path":{"commands":[{"type":"move","to":[0,0]},{"type":"line","to":[4,0]}]}},"fill":false,"stroke":{"width":1}}})).unwrap();
    let limits = ResourceLimits {
        max_total_vector_commands: 2,
        ..Default::default()
    };
    scene.validate_with_limits(&limits).unwrap();
    scene.output = Some(serde_json::from_value(temporal(2, 1, 1)).unwrap());
    assert!(scene.validate_with_limits(&limits).is_err());
    scene.output = None;
    scene.layers[0].content=serde_json::from_value(json!({"type":"particles","radius":1,"emitter":{"seed":1,"start_frame":0,"interval_frames":1,"burst_count":1,"lifetime_frames":4096,"emissions":null,
        "origin":[0,0],"position_spread":[0,0],"velocity_min":[0,0],"velocity_max":[0,0],"acceleration":[0,0]}})).unwrap();
    let mut second = scene.layers[0].clone();
    second.id = "second".into();
    scene.layers.push(second);
    scene.validate().unwrap();
    scene.output = Some(serde_json::from_value(temporal(2, 1, 1)).unwrap());
    assert!(
        scene
            .validate()
            .unwrap_err()
            .iter()
            .any(|e| e.message.contains("particle"))
    );
}

#[test]
fn discrete_effect_ticks_keep_fractional_times_on_their_exact_held_phase() {
    let sample = at((1_u64 << 53) + 17, 3, 4);
    let local = at(29, 1, 2);
    assert_eq!(
        EffectClock::Owner.tick_sample(sample, local, 3),
        sample.whole() / 3
    );
    assert_eq!(EffectClock::Layer.tick_sample(sample, local, 3), 9);
}

#[test]
fn integral_sampled_named_and_vector_progress_preserve_legacy_wide_interval_bits() {
    let mut wire = value();
    wire["duration_frames"] = u64::MAX.into();
    wire["rig"] = json!({"bones":[{"id":"root"}],"poses":[{"id":"a","bones":[]},{"id":"b","bones":[{"bone":"root","delta":{"x":999999999}}]}],
        "playback":{"poses":[{"frame":0,"value":"a"},{"frame":u64::MAX,"value":"b"}]}});
    wire["layers"][0]["rig_attachment"] = json!({"bone":"root"});
    let scene: Scene = serde_json::from_value(wire).unwrap();
    for frame in [0, 1, 1_u64 << 53, u64::MAX - 1] {
        assert_eq!(
            scene.evaluate_tree(frame).unwrap().layers[0].rig,
            scene
                .evaluate_tree_sample(FrameSample::integer(frame))
                .unwrap()
                .layers[0]
                .rig
        );
    }
    let shape:VectorShape=serde_json::from_value(json!({"source":{"type":"inline","path":{"commands":[{"type":"move","to":[0,0]},{"type":"line","to":[4,0]}]}},"fill":false,"stroke":{"width":1},
        "reveal":{"keyframes":[{"frame":0,"range":{"start":0,"end":0}},{"frame":u64::MAX,"range":{"start":0.5,"end":1}}]},
        "morph":{"target":{"type":"inline","path":{"commands":[{"type":"move","to":[0,0]},{"type":"line","to":[8,0]}]}},"keyframes":[{"frame":0,"progress":0},{"frame":u64::MAX,"progress":1}]}})).unwrap();
    assert_eq!(
        shape.reveal_at(u64::MAX - 1),
        shape.reveal_at_sample(FrameSample::integer(u64::MAX - 1))
    );
    assert_eq!(
        shape.morph_at(u64::MAX - 1),
        shape.morph_at_sample(FrameSample::integer(u64::MAX - 1))
    );
}

#[test]
fn schema_ten_publishes_temporal_wire_while_all_nine_legacy_documents_stay_frozen() {
    let published: Value =
        serde_json::from_str(include_str!("../../../schema/scene-v10.schema.json")).unwrap();
    assert_eq!(schema_json_for_version(10).unwrap(), published);
    // Ten is now historical; its published file must never inherit later Layer properties.
    assert!(
        published["$defs"]["Layer"]["properties"]
            .get("geometry")
            .is_none()
    );
    assert_eq!(published["properties"]["schema_version"]["const"], 10);
    assert!(
        published["$defs"]["OutputSettings"]["properties"]
            .get("temporal")
            .is_some()
    );
    let frozen_nine: Value =
        serde_json::from_str(include_str!("../../../schema/scene-v9.schema.json")).unwrap();
    assert_eq!(schema_json_for_version(9).unwrap(), frozen_nine);
    assert!(
        frozen_nine["$defs"]["OutputSettings"]["properties"]
            .get("temporal")
            .is_none()
    );
    // The existing eight-version golden tests retain their frozen value comparisons.
    for version in 1..=9 {
        assert!(schema_json_for_version(version).is_ok());
    }
}
