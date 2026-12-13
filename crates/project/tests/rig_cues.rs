//! Cue projection preserves authored rig keys and prevents early interpolation.
use rve_project::{
    Project,
    rig_cues::{RigCueScript, prepare_rig_cues},
};
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

fn scene() -> Value {
    json!({"schema_version":8,"name":"Rig cues","width":32,"height":32,
        "fps":{"numerator":30000,"denominator":1001},"duration_frames":10,
        "background":[0,0,0,0],"fonts":[],
        "audio":{"sample_rate":48000,"channels":1,"assets":[],"tracks":[],"word_cues":[
            {"text":"one","start_sample":1602,"end_sample":1603},
            {"text":"two","start_sample":3204,"end_sample":3205},
            {"text":"last","start_sample":16015,"end_sample":16016}]},
        "rig":{"bones":[{"id":"root"}],"poses":[{"id":"idle","bones":[]},
            {"id":"move","bones":[{"bone":"root","delta":{"x":10}}]}],
            "expressions":[{"id":"shown","parts":[]},{"id":"hidden","parts":[{"layer":"actor","delta":{"opacity":0}}]}],
            "playback":{"poses":[{"frame":0,"value":"idle","easing":{"type":"step"}}],
                "expressions":[{"frame":0,"value":"shown","easing":{"type":"step"}}]}},
        "layers":[{"id":"actor","content":{"type":"rect","width":6,"height":6},
            "transform":{"x":4,"y":4},"color":[1,0,0,1],"rig_attachment":{"bone":"root"}}]})
}

fn open_project(value: &Value) -> (Project, PathBuf) {
    // The host wall clock may have coarse resolution across concurrent test threads.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "rig-cues-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("scene.json");
    fs::write(&path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
    (Project::open(&path).unwrap(), root)
}

fn script(actions: Value) -> RigCueScript {
    serde_json::from_value(json!({"version":1,"actions":actions})).unwrap()
}

#[test]
fn rational_boundaries_preserve_tracks_and_reject_ambiguous_keys() {
    let (project, root) = open_project(&scene());
    let original = project.scene.clone();
    let actions = script(json!([
        {"cue_index":0,"boundary":"start","pose":"move"},
        {"cue_index":0,"boundary":"end","expression":"hidden"}
    ]));
    let result = prepare_rig_cues(&project, &actions).unwrap();
    // Both distinct tracks may fire at frame 2, the first frame not before samples 1602/1603.
    assert_eq!(
        result
            .placements
            .iter()
            .map(|x| x.frame)
            .collect::<Vec<_>>(),
        [2, 2]
    );
    let rig = result.scene.rig.as_ref().unwrap();
    assert_eq!(
        rig.playback.poses[0],
        original.rig.as_ref().unwrap().playback.poses[0]
    );
    assert_eq!(
        rig.playback.expressions[0],
        original.rig.as_ref().unwrap().playback.expressions[0]
    );
    assert_eq!(project.scene, original);
    let shifted = prepare_rig_cues(
        &project,
        &script(json!([{"cue_index":0,"boundary":"start","offset_frames":-1,"pose":"move"}])),
    )
    .unwrap();
    assert_eq!(shifted.placements[0].frame, 1);
    let collision = script(json!([
        {"cue_index":0,"boundary":"start","pose":"move"},
        {"cue_index":0,"boundary":"end","pose":"idle"}
    ]));
    assert!(prepare_rig_cues(&project, &collision).is_err());
    // A prior inserted linear key must not begin interpolating toward a later cue early.
    let early = script(json!([
        {"cue_index":0,"boundary":"start","pose":"move","easing":{"type":"linear"}},
        {"cue_index":1,"boundary":"start","pose":"idle"}
    ]));
    assert!(prepare_rig_cues(&project, &early).is_err());
    assert!(
        prepare_rig_cues(
            &project,
            &script(json!([{"cue_index":2,"boundary":"end","pose":"move"}]))
        )
        .is_err()
    );
    assert!(
        prepare_rig_cues(
            &project,
            &script(json!([{"cue_index":0,"boundary":"start","offset_frames":-3,"pose":"move"}]))
        )
        .is_err()
    );
    assert!(
        prepare_rig_cues(
            &project,
            &script(json!([{"cue_index":99,"boundary":"start","pose":"move"}]))
        )
        .is_err()
    );
    assert!(
        prepare_rig_cues(
            &project,
            &script(json!([{"cue_index":0,"boundary":"start","pose":"unknown"}]))
        )
        .is_err()
    );
    // A linear predecessor would begin moving before the cue; preserving it must reject the edit.
    let mut linear = scene();
    linear["rig"]["playback"]["poses"][0]["easing"] = json!({"type":"linear"});
    let (linear_project, linear_root) = open_project(&linear);
    assert!(
        prepare_rig_cues(
            &linear_project,
            &script(json!([{"cue_index":0,"boundary":"start","pose":"move"}]))
        )
        .is_err()
    );
    // An isolated later first key would be held from frame zero by the rig evaluator.
    let mut unanchored = scene();
    unanchored["rig"]["playback"]["poses"] = json!([]);
    let (unanchored_project, unanchored_root) = open_project(&unanchored);
    assert!(
        prepare_rig_cues(
            &unanchored_project,
            &script(json!([{"cue_index":0,"boundary":"start","pose":"move"}]))
        )
        .is_err()
    );
    fs::remove_dir_all(unanchored_root).unwrap();
    // An initial cue at zero can itself supply the initial state.
    unanchored["audio"]["word_cues"][0]["start_sample"] = json!(0);
    let (zero_project, zero_root) = open_project(&unanchored);
    let zero = prepare_rig_cues(
        &zero_project,
        &script(json!([{"cue_index":0,"boundary":"start","pose":"move"}])),
    )
    .unwrap();
    assert_eq!(zero.placements[0].frame, 0);
    fs::remove_dir_all(zero_root).unwrap();
    fs::remove_dir_all(linear_root).unwrap();
    fs::remove_dir_all(root).unwrap();
}

fn transitions(actions: Value) -> rve_project::rig_cues::RigCueTransitionScript {
    serde_json::from_value(json!({"version":2,"actions":actions})).unwrap()
}

#[test]
fn arrival_transitions_reach_the_pose_on_the_audio_cue_boundary() {
    use rve_project::rig_cues::{RigCueTransitionScript, prepare_rig_cue_transitions};
    use rve_render::{Backend, Renderer};
    let (project, root) = open_project(&scene());
    let script: RigCueTransitionScript = serde_json::from_value(json!({"version":3,"actions":[
        {"cue_index":1,"boundary":"start","duration_frames":2,"pose":"move","expression":"hidden"}
    ]}))
    .unwrap();
    let prepared = prepare_rig_cue_transitions(&project, &script).unwrap();
    // Sample 3204 maps to frame 3 at 30000/1001 FPS; the transition starts at frame 1.
    assert_eq!(prepared.placements[0].sample, 3204);
    assert_eq!(prepared.placements[0].start_frame, 1);
    assert_eq!(prepared.placements[0].end_frame, 3);
    let mut renderer =
        Renderer::new_with_inputs(&prepared.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let pixel = |frame: &rve_render::Frame, x: usize| -> [u8; 4] {
        frame.rgba[(6 * 32 + x) * 4..(6 * 32 + x) * 4 + 4]
            .try_into()
            .unwrap()
    };
    assert_eq!(
        pixel(&renderer.render(&prepared.scene, 1).unwrap(), 6),
        [255, 0, 0, 255]
    );
    assert_eq!(
        pixel(&renderer.render(&prepared.scene, 2).unwrap(), 11),
        [255, 0, 0, 128]
    );
    assert_eq!(
        pixel(&renderer.render(&prepared.scene, 3).unwrap(), 16),
        [0, 0, 0, 0]
    );
    // The cue at frame 2 cannot accommodate a two-frame anticipation and a prior anchor.
    let underflow: RigCueTransitionScript = serde_json::from_value(json!({"version":3,"actions":[
        {"cue_index":0,"boundary":"start","duration_frames":3,"pose":"move"}
    ]}))
    .unwrap();
    assert!(prepare_rig_cue_transitions(&project, &underflow).is_err());
    let no_anchor: RigCueTransitionScript = serde_json::from_value(json!({"version":3,"actions":[
        {"cue_index":0,"boundary":"start","duration_frames":2,"pose":"move"}
    ]}))
    .unwrap();
    assert!(prepare_rig_cue_transitions(&project, &no_anchor).is_err());
    // Distinct cue actions cannot silently replace the same anchored interval.
    let overlapping: RigCueTransitionScript =
        serde_json::from_value(json!({"version":3,"actions":[
            {"cue_index":1,"boundary":"start","duration_frames":2,"pose":"move"},
            {"cue_index":1,"boundary":"end","duration_frames":2,"pose":"idle"}
        ]}))
        .unwrap();
    assert!(prepare_rig_cue_transitions(&project, &overlapping).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn bounded_transitions_hold_until_cue_and_reach_target_at_exact_duration() {
    use rve_project::rig_cues::prepare_rig_cue_transitions;
    use rve_render::{Backend, Renderer};
    let mut value = scene();
    // Preserve a later authored key as well as the initial anchor.
    value["rig"]["playback"]["poses"]
        .as_array_mut()
        .unwrap()
        .push(json!({"frame":9,"value":"idle","easing":{"type":"step"}}));
    let (project, root) = open_project(&value);
    let original = project.scene.clone();
    let prepared = prepare_rig_cue_transitions(
        &project,
        &transitions(json!([
            {"cue_index":0,"boundary":"end","duration_frames":4,"pose":"move","expression":"hidden"}
        ])),
    )
    .unwrap();
    assert_eq!(prepared.placements[0].sample, 1603);
    assert_eq!(prepared.placements[0].start_frame, 2);
    assert_eq!(prepared.placements[0].end_frame, 6);
    let rig = prepared.scene.rig.as_ref().unwrap();
    assert_eq!(
        rig.playback.poses[0],
        original.rig.as_ref().unwrap().playback.poses[0]
    );
    assert_eq!(
        rig.playback.poses[3],
        original.rig.as_ref().unwrap().playback.poses[1]
    );
    let mut renderer =
        Renderer::new_with_inputs(&prepared.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let pixel = |frame: &rve_render::Frame, x: usize| -> [u8; 4] {
        frame.rgba[(6 * 32 + x) * 4..(6 * 32 + x) * 4 + 4]
            .try_into()
            .unwrap()
    };
    for frame in [0, 1, 2] {
        assert_eq!(
            pixel(&renderer.render(&prepared.scene, frame).unwrap(), 6),
            [255, 0, 0, 255]
        );
    }
    let middle = renderer.render(&prepared.scene, 4).unwrap();
    assert_eq!(pixel(&middle, 6), [0, 0, 0, 0]);
    assert_eq!(pixel(&middle, 11), [255, 0, 0, 128]);
    let end = renderer.render(&prepared.scene, 6).unwrap();
    assert_eq!(pixel(&end, 16), [0, 0, 0, 0]);
    assert_eq!(project.scene, original);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn transitions_reject_collisions_overlaps_bad_anchors_and_invalid_ends() {
    use rve_project::rig_cues::prepare_rig_cue_transitions;
    let (mut project, root) = open_project(&scene());
    let action = json!({"cue_index":0,"boundary":"start","duration_frames":2,"pose":"move"});
    for changed in [
        json!({"duration_frames":0}),
        json!({"duration_frames":8}),
        json!({"duration_frames":u64::MAX}),
        json!({"pose":"missing"}),
        json!({"offset_frames":-2}),
        json!({"cue_index":99}),
    ] {
        let mut invalid = action.clone();
        invalid
            .as_object_mut()
            .unwrap()
            .extend(changed.as_object().unwrap().clone());
        assert!(prepare_rig_cue_transitions(&project, &transitions(json!([invalid]))).is_err());
    }
    for second in [
        json!({"cue_index":0,"boundary":"end","duration_frames":1,"pose":"idle"}),
        json!({"cue_index":1,"boundary":"start","duration_frames":1,"pose":"idle"}),
    ] {
        // Same-start overlap and touching the first transition's exact end are ambiguous.
        assert!(
            prepare_rig_cue_transitions(&project, &transitions(json!([action, second]))).is_err()
        );
    }
    // Reverse JSON order must still derive the second transition from the first target.
    let sequence = prepare_rig_cue_transitions(
        &project,
        &transitions(json!([
            {"cue_index":1,"boundary":"start","offset_frames":1,"duration_frames":2,"pose":"idle"},
            {"cue_index":0,"boundary":"start","duration_frames":1,"pose":"move"}
        ])),
    )
    .unwrap();
    let keys = &sequence.scene.rig.as_ref().unwrap().playback.poses;
    assert_eq!(
        keys.iter()
            .map(|key| (key.frame, key.value.as_str()))
            .collect::<Vec<_>>(),
        [
            (0, "idle"),
            (2, "idle"),
            (3, "move"),
            (4, "move"),
            (6, "idle")
        ]
    );
    project.scene.rig.as_mut().unwrap().playback.poses[0].easing = rve_scene::Easing::Linear;
    assert!(prepare_rig_cue_transitions(&project, &transitions(json!([action]))).is_err());
    project.scene.rig.as_mut().unwrap().playback.poses[0].easing = rve_scene::Easing::Step;
    project
        .scene
        .rig
        .as_mut()
        .unwrap()
        .playback
        .poses
        .push(rve_scene::NamedKeyframe {
            frame: 3,
            value: "idle".into(),
            easing: rve_scene::Easing::Step,
        });
    assert!(prepare_rig_cue_transitions(&project, &transitions(json!([action]))).is_err());
    fs::remove_dir_all(root).unwrap();
}

fn instance_scene() -> Value {
    let mut root = scene();
    let actor_layers = root["layers"].clone();
    let rig = root["rig"].take();
    root.as_object_mut().unwrap().remove("rig");
    root["compositions"] = json!([
        {"id":"actor_def","width":32,"height":32,"duration_frames":10,
         "background":[0,0,0,0],"layers":actor_layers,"rig":rig},
        {"id":"container","width":32,"height":32,"duration_frames":10,
         "background":[0,0,0,0],"layers":[{"id":"inner","start_frame":1,"color":[1,1,1,1],
             "content":{"type":"composition","composition":"actor_def"}}]}
    ]);
    root["layers"] = json!([
        {"id":"first","start_frame":1,"color":[1,1,1,1],"content":{"type":"composition","composition":"container"}},
        {"id":"second","start_frame":1,"color":[1,1,1,1],"content":{"type":"composition","composition":"container"}}
    ]);
    root
}

#[test]
fn instance_cues_follow_nested_clocks_and_disclose_shared_owner() {
    use rve_project::rig_instance_cues::{InstanceRigCueScript, prepare_instance_rig_cues};
    let (project, root) = open_project(&instance_scene());
    let original = project.scene.clone();
    let script: InstanceRigCueScript = serde_json::from_value(json!({"version":1,
        "instance_path":["first","inner"],
        "actions":[{"cue_index":1,"boundary":"start","pose":"move"}]}))
    .unwrap();
    let result = prepare_instance_rig_cues(&project, &script).unwrap();
    assert_eq!(project.scene, original);
    // Root frame 3 reaches container frame 2 and actor frame 1.
    assert_eq!(
        (
            result.placements[0].root_frame,
            result.placements[0].local_frame
        ),
        (3, 1)
    );
    assert_eq!(result.owner_definition.as_deref(), Some("container"));
    assert_eq!(result.target_definition, "actor_def");
    let owner = result
        .scene
        .compositions
        .iter()
        .find(|c| c.id == "container")
        .unwrap();
    let keys = &owner.layers[0].rig_playback.as_ref().unwrap().poses;
    assert_eq!(
        keys.iter()
            .map(|k| (k.frame, k.value.as_str()))
            .collect::<Vec<_>>(),
        [(0, "idle"), (1, "move")]
    );
    // Both root instances reference the edited owner definition; the report names that scope.
    let tree = result.scene.evaluate_tree(3).unwrap();
    for outer in &tree.layers {
        let actor = outer.child.as_ref().unwrap().layers[0]
            .child
            .as_ref()
            .unwrap();
        assert_eq!(actor.frame, 1);
        assert_eq!(actor.scope, Some("actor_def"));
    }
    let bad: InstanceRigCueScript = serde_json::from_value(json!({"version":1,
        "instance_path":["first","inner"],
        "actions":[{"cue_index":1,"boundary":"start","pose":"move"},
                   {"cue_index":1,"boundary":"end","pose":"idle"}]}))
    .unwrap();
    assert!(prepare_instance_rig_cues(&project, &bad).is_err());
    let inactive: InstanceRigCueScript = serde_json::from_value(json!({"version":1,
        "instance_path":["first","inner"],
        "actions":[{"cue_index":0,"boundary":"start","offset_frames":-1,"pose":"move"}]}))
    .unwrap();
    assert!(prepare_instance_rig_cues(&project, &inactive).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn instance_cues_use_reverse_timeline_without_claiming_root_anticipation() {
    use rve_project::rig_instance_cues::{InstanceRigCueScript, prepare_instance_rig_cues};
    let mut input = instance_scene();
    input["layers"][0]["timeline"] = json!({"stages":[{"stagger_index":0,"mapping":{
        "start_frame":0,"delay_frames":0,"stagger_frames":0,"duration_frames":10,
        "iterations":1,"direction":"reverse"}}]});
    let (project, root) = open_project(&input);
    let script: InstanceRigCueScript = serde_json::from_value(json!({"version":1,
        "instance_path":["first","inner"],
        "actions":[{"cue_index":1,"boundary":"start","pose":"move"}]}))
    .unwrap();
    let result = prepare_instance_rig_cues(&project, &script).unwrap();
    // Reverse root frame 3 maps to container frame 6 and then actor frame 5.
    assert_eq!(
        (
            result.placements[0].root_frame,
            result.placements[0].local_frame
        ),
        (3, 5)
    );
    // Reverse playback can expose a local key before its selected root frame.
    let before = result.scene.evaluate_tree(2).unwrap();
    let first = before
        .layers
        .iter()
        .find(|l| l.layer.id == "first")
        .unwrap();
    let actor = first.child.as_ref().unwrap().layers[0]
        .child
        .as_ref()
        .unwrap();
    assert_eq!(actor.frame, 6);
    let original_before = project.scene.evaluate_tree(2).unwrap();
    let original_first = original_before
        .layers
        .iter()
        .find(|l| l.layer.id == "first")
        .unwrap();
    let original_actor = original_first.child.as_ref().unwrap().layers[0]
        .child
        .as_ref()
        .unwrap();
    assert_ne!(
        actor.layers[0].rig.unwrap().source.matrix,
        original_actor.layers[0].rig.unwrap().source.matrix
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn isolated_instance_cues_preserve_siblings_and_earlier_cpu_frames() {
    use rve_project::rig_instance_cues::{InstanceRigCueScript, prepare_instance_rig_cues};
    use rve_render::{Backend, Renderer};
    let mut input = instance_scene();
    input["layers"][1]["transform"] = json!({"y":16});
    let (project, root) = open_project(&input);
    let script: InstanceRigCueScript = serde_json::from_value(json!({"version":2,
        "instance_path":["first","inner"],
        "actions":[{"cue_index":1,"boundary":"start","pose":"move"}]}))
    .unwrap();
    let prepared = prepare_instance_rig_cues(&project, &script).unwrap();
    let repeat = prepare_instance_rig_cues(&project, &script).unwrap();
    assert_eq!(prepared.scene, repeat.scene);
    assert_eq!(prepared.cloned_definitions.len(), 1);
    assert_eq!(prepared.cloned_definitions[0].source, "container");
    assert_eq!(
        prepared.owner_definition.as_deref(),
        Some(prepared.cloned_definitions[0].clone.as_str())
    );
    assert_eq!(
        (
            prepared.placements[0].root_frame,
            prepared.placements[0].local_frame
        ),
        (3, 1)
    );
    let mut original =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let mut changed =
        Renderer::new_with_inputs(&prepared.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    // Complete frame equality before the cue checks both original instance paths.
    for frame in [2, 0, 1] {
        assert_eq!(
            original.render(&project.scene, frame).unwrap().rgba,
            changed.render(&prepared.scene, frame).unwrap().rgba
        );
    }
    let before = original.render(&project.scene, 3).unwrap();
    let after = changed.render(&prepared.scene, 3).unwrap();
    let pixel = |frame: &rve_render::Frame, x: usize, y: usize| -> [u8; 4] {
        frame.rgba[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4]
            .try_into()
            .unwrap()
    };
    assert_eq!(pixel(&before, 5, 5), [255, 0, 0, 255]);
    assert_eq!(pixel(&after, 5, 5), [0, 0, 0, 0]);
    assert_eq!(pixel(&after, 15, 5), [255, 0, 0, 255]);
    assert_eq!(pixel(&before, 5, 21), [255, 0, 0, 255]);
    assert_eq!(pixel(&after, 5, 21), [255, 0, 0, 255]);
    assert_eq!(pixel(&after, 15, 21), [0, 0, 0, 0]);
    // An authored definition with the deterministic copy ID must not be replaced.
    let mut collision = input.clone();
    let mut occupied = collision["compositions"][1].clone();
    occupied["id"] = json!(prepared.cloned_definitions[0].clone);
    collision["compositions"]
        .as_array_mut()
        .unwrap()
        .push(occupied);
    let (conflicting, other_root) = open_project(&collision);
    assert!(prepare_instance_rig_cues(&conflicting, &script).is_err());
    fs::remove_dir_all(other_root).unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn isolated_cues_clone_each_ancestor_in_a_deeper_path() {
    use rve_project::rig_instance_cues::{InstanceRigCueScript, prepare_instance_rig_cues};
    let mut input = instance_scene();
    input["compositions"].as_array_mut().unwrap().push(
        json!({"id":"wrapper","width":32,"height":32,
        "duration_frames":10,"background":[0,0,0,0],"layers":[{"id":"branch","color":[1,1,1,1],
            "content":{"type":"composition","composition":"container"}}]}),
    );
    input["layers"][0]["content"]["composition"] = json!("wrapper");
    input["layers"][1]["content"]["composition"] = json!("wrapper");
    let (project, root) = open_project(&input);
    let script: InstanceRigCueScript = serde_json::from_value(json!({"version":2,
        "instance_path":["first","branch","inner"],
        "actions":[{"cue_index":1,"boundary":"start","pose":"move"}]}))
    .unwrap();
    let result = prepare_instance_rig_cues(&project, &script).unwrap();
    assert_eq!(
        result
            .cloned_definitions
            .iter()
            .map(|x| x.source.as_str())
            .collect::<Vec<_>>(),
        ["wrapper", "container"]
    );
    assert_eq!(
        (
            result.placements[0].root_frame,
            result.placements[0].local_frame
        ),
        (3, 1)
    );
    let tree = result.scene.evaluate_tree(3).unwrap();
    let actor = |outer: &rve_scene::EvaluatedLayer<'_>| {
        let visual = outer.child.as_ref().unwrap();
        let nested = visual.layers[0].child.as_ref().unwrap();
        nested.layers[0].child.as_ref().unwrap().layers[0]
            .rig
            .unwrap()
            .source
            .matrix
    };
    let first = tree.layers.iter().find(|x| x.layer.id == "first").unwrap();
    let second = tree.layers.iter().find(|x| x.layer.id == "second").unwrap();
    assert_ne!(actor(first), actor(second));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn instance_transitions_respect_local_clock_isolation_and_bounds() {
    use rve_project::rig_instance_transitions::{
        InstanceTransitionScript, prepare_instance_transitions,
    };
    let (project, root) = open_project(&instance_scene());
    let original = project.scene.clone();
    let make = |action: Value| -> InstanceTransitionScript {
        serde_json::from_value(json!({"version":1,"isolate":true,
        "instance_path":["first","inner"],"actions":[action]}))
        .unwrap()
    };
    let result = prepare_instance_transitions(
        &project,
        &make(json!({"cue_index":1,"boundary":"start",
        "anchor":"start","duration_local_frames":2,"pose":"move","easing":{"type":"linear"}})),
    )
    .unwrap();
    assert_eq!(
        (
            result.placements[0].root_frame,
            result.placements[0].local_start,
            result.placements[0].local_end
        ),
        (3, 1, 3)
    );
    assert_eq!(project.scene, original);
    assert_eq!(result.cloned_definitions.len(), 1);
    let owner = result
        .scene
        .compositions
        .iter()
        .find(|c| Some(&c.id) == result.owner_definition.as_ref())
        .unwrap();
    let keys = &owner.layers[0].rig_playback.as_ref().unwrap().poses;
    assert_eq!(
        keys.iter()
            .map(|k| (k.frame, k.value.as_str()))
            .collect::<Vec<_>>(),
        [(0, "idle"), (1, "idle"), (3, "move")]
    );
    // Invalid intervals and unknown rig states must never change the source project.
    for action in [
        json!({"cue_index":1,"boundary":"start","anchor":"start","duration_local_frames":0,"pose":"move"}),
        json!({"cue_index":1,"boundary":"start","anchor":"end","duration_local_frames":2,"pose":"move"}),
        json!({"cue_index":1,"boundary":"start","anchor":"start","duration_local_frames":9,"pose":"move"}),
        json!({"cue_index":1,"boundary":"start","anchor":"start","duration_local_frames":2,"pose":"missing"}),
    ] {
        assert!(prepare_instance_transitions(&project, &make(action)).is_err());
    }
    let overlapping: InstanceTransitionScript = serde_json::from_value(json!({"version":1,"isolate":true,
        "instance_path":["first","inner"],"actions":[
            {"cue_index":1,"boundary":"start","anchor":"start","duration_local_frames":2,"pose":"move"},
            {"cue_index":1,"boundary":"end","anchor":"start","duration_local_frames":2,"pose":"idle"}
        ]})).unwrap();
    assert!(prepare_instance_transitions(&project, &overlapping).is_err());
    assert_eq!(project.scene, original);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn shared_instance_transition_edits_both_rig_tracks_in_owner() {
    use rve_project::rig_instance_transitions::{
        InstanceTransitionScript, prepare_instance_transitions,
    };
    let (project, root) = open_project(&instance_scene());
    let script: InstanceTransitionScript =
        serde_json::from_value(json!({"version":1,"isolate":false,
        "instance_path":["first","inner"],"actions":[{"cue_index":1,"boundary":"start",
        "anchor":"start","duration_local_frames":2,"pose":"move","expression":"hidden"}]}))
        .unwrap();
    let result = prepare_instance_transitions(&project, &script).unwrap();
    assert!(result.cloned_definitions.is_empty());
    assert_eq!(result.owner_definition.as_deref(), Some("container"));
    let owner = result
        .scene
        .compositions
        .iter()
        .find(|c| c.id == "container")
        .unwrap();
    let playback = owner.layers[0].rig_playback.as_ref().unwrap();
    // Shared ownership intentionally updates both pose and expression on the common definition.
    assert_eq!(
        playback
            .poses
            .iter()
            .map(|key| key.frame)
            .collect::<Vec<_>>(),
        [0, 1, 3]
    );
    assert_eq!(
        playback
            .expressions
            .iter()
            .map(|key| key.frame)
            .collect::<Vec<_>>(),
        [0, 1, 3]
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn instance_transition_reverse_maps_local_end_to_cue() {
    use rve_project::rig_instance_transitions::{
        InstanceTransitionScript, prepare_instance_transitions,
    };
    let mut input = instance_scene();
    input["layers"][0]["timeline"] = json!({"stages":[{"stagger_index":0,"mapping":{
        "start_frame":0,"delay_frames":0,"stagger_frames":0,"duration_frames":10,"iterations":1,"direction":"reverse"}}]});
    let (project, root) = open_project(&input);
    let script: InstanceTransitionScript = serde_json::from_value(json!({"version":1,"isolate":true,
        "instance_path":["first","inner"],"actions":[{"cue_index":1,"boundary":"start","anchor":"end",
        "duration_local_frames":2,"pose":"move","easing":{"type":"linear"}}]})).unwrap();
    let result = prepare_instance_transitions(&project, &script).unwrap();
    assert_eq!(
        (
            result.placements[0].root_frame,
            result.placements[0].local_start,
            result.placements[0].local_end
        ),
        (3, 3, 5)
    );
    // In reverse playback the local end appears before the local start on the root timeline.
    let frames: Vec<_> = (3..=5)
        .map(|frame| {
            let tree = result.scene.evaluate_tree(frame).unwrap();
            tree.layers[0].child.as_ref().unwrap().layers[0]
                .child
                .as_ref()
                .unwrap()
                .frame
        })
        .collect();
    assert_eq!(frames, [5, 4, 3]);
    fs::remove_dir_all(root).unwrap();
}
