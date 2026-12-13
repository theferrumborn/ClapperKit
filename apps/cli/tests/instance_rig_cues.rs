//! Exercise nested cue authoring and raster behavior through the real CLI.
use rve_project::Project;
use rve_render::{Backend, Renderer};
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn nested_instance_cue_publishes_a_scene_and_moves_at_the_mapped_frame() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "instance-rig-cli-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("pulse.wav"),
        include_bytes!("../../../examples/rig-cue/pulse.wav"),
    )
    .unwrap();
    let mut scene: Value =
        serde_json::from_slice(include_bytes!("../../../examples/rig-cue/scene.json")).unwrap();
    let rig = scene["rig"].take();
    scene.as_object_mut().unwrap().remove("rig");
    let layers = scene["layers"].clone();
    scene["compositions"] = json!([{"id":"actor_def","width":64,"height":64,"duration_frames":10,
        "background":[0,0,0,0],"layers":layers,"rig":rig}]);
    scene["layers"] = json!([{"id":"character","start_frame":1,"color":[1,1,1,1],
        "content":{"type":"composition","composition":"actor_def"}}]);
    let source = root.join("scene.json");
    let script = root.join("script.json");
    let output = root.join("output.json");
    fs::write(&source, serde_json::to_vec_pretty(&scene).unwrap()).unwrap();
    fs::write(
        &script,
        serde_json::to_vec(&json!({"version":1,"instance_path":["character"],
        "actions":[{"cue_index":0,"boundary":"start","pose":"move"}]}))
        .unwrap(),
    )
    .unwrap();
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .args([
                "apply-instance-rig-cues",
                source.to_str().unwrap(),
                "--script",
                script.to_str().unwrap(),
                "--output",
                output.to_str().unwrap(),
            ])
            .output()
            .unwrap()
    };
    let result = run();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["placements"][0]["root_frame"], 2);
    assert_eq!(report["placements"][0]["local_frame"], 1);
    assert_eq!(report["target_definition"], "actor_def");
    assert!(report["owner_definition"].is_null());
    let project = Project::open(&output).unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let before = renderer.render(&project.scene, 1).unwrap();
    let after = renderer.render(&project.scene, 2).unwrap();
    let pixel = |frame: &rve_render::Frame, x: usize, y: usize| -> [u8; 4] {
        frame.rgba[(y * 64 + x) * 4..(y * 64 + x) * 4 + 4]
            .try_into()
            .unwrap()
    };
    assert_eq!(pixel(&before, 6, 10), [255, 0, 0, 255]);
    assert_eq!(pixel(&after, 6, 10), [0, 0, 0, 255]);
    assert_eq!(pixel(&after, 26, 10), [255, 0, 0, 255]);
    // A second publication must fail without replacing the existing scene.
    let bytes = fs::read(&output).unwrap();
    assert!(!run().status.success());
    assert_eq!(fs::read(&output).unwrap(), bytes);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn version_two_isolates_the_selected_shared_instance() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "instance-isolation-cli-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir_all(&root).unwrap();
    let scene = json!({"schema_version":8,"name":"Isolated rig cue","width":32,"height":32,
        "fps":{"numerator":30000,"denominator":1001},"duration_frames":10,"background":[0,0,0,0],"fonts":[],
        "audio":{"sample_rate":48000,"channels":1,"assets":[],"tracks":[],"word_cues":[{"text":"go","start_sample":3204,"end_sample":3205}]},
        "compositions":[
          {"id":"actor_def","width":32,"height":32,"duration_frames":10,"background":[0,0,0,0],
           "rig":{"bones":[{"id":"root"}],"poses":[{"id":"idle","bones":[]},{"id":"move","bones":[{"bone":"root","delta":{"x":10}}]}],
               "expressions":[],"playback":{"poses":[{"frame":0,"value":"idle","easing":{"type":"step"}}],"expressions":[]}},
           "layers":[{"id":"actor","content":{"type":"rect","width":6,"height":6},"transform":{"x":4,"y":4},"color":[1,0,0,1],"rig_attachment":{"bone":"root"}}]},
          {"id":"container","width":32,"height":32,"duration_frames":10,"background":[0,0,0,0],"layers":[
              {"id":"inner","start_frame":1,"color":[1,1,1,1],"content":{"type":"composition","composition":"actor_def"}}]}],
        "layers":[{"id":"first","start_frame":1,"color":[1,1,1,1],"content":{"type":"composition","composition":"container"}},
                  {"id":"second","start_frame":1,"transform":{"y":16},"color":[1,1,1,1],"content":{"type":"composition","composition":"container"}}]});
    let source = root.join("scene.json");
    let script = root.join("script.json");
    let output = root.join("output.json");
    fs::write(&source, serde_json::to_vec(&scene).unwrap()).unwrap();
    fs::write(
        &script,
        serde_json::to_vec(&json!({"version":2,"instance_path":["first","inner"],
        "actions":[{"cue_index":0,"boundary":"start","pose":"move"}]}))
        .unwrap(),
    )
    .unwrap();
    let response = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "apply-instance-rig-cues",
            source.to_str().unwrap(),
            "--script",
            script.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        response.status.success(),
        "{}",
        String::from_utf8_lossy(&response.stderr)
    );
    let report: Value = serde_json::from_slice(&response.stdout).unwrap();
    assert_eq!(report["cloned_definitions"].as_array().unwrap().len(), 1);
    assert_eq!(report["cloned_definitions"][0]["source"], "container");
    assert_eq!(report["placements"][0]["root_frame"], 3);
    let project = Project::open(&output).unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let frame = renderer.render(&project.scene, 3).unwrap();
    let pixel = |x: usize, y: usize| -> [u8; 4] {
        frame.rgba[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4]
            .try_into()
            .unwrap()
    };
    assert_eq!(pixel(15, 5), [255, 0, 0, 255]);
    assert_eq!(pixel(5, 21), [255, 0, 0, 255]);
    assert_eq!(pixel(15, 21), [0, 0, 0, 0]);
    // The same nested path can transition smoothly while its sibling remains unchanged.
    let transition_output = root.join("transition.json");
    fs::write(
        &script,
        serde_json::to_vec(&json!({"version":1,"isolate":true,
        "instance_path":["first","inner"],"actions":[{"cue_index":0,"boundary":"start",
        "duration_local_frames":2,"anchor":"start","pose":"move","easing":{"type":"linear"}}]}))
        .unwrap(),
    )
    .unwrap();
    let transition = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "apply-instance-rig-cue-transitions",
            source.to_str().unwrap(),
            "--script",
            script.to_str().unwrap(),
            "--output",
            transition_output.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        transition.status.success(),
        "{}",
        String::from_utf8_lossy(&transition.stderr)
    );
    let report: Value = serde_json::from_slice(&transition.stdout).unwrap();
    assert_eq!(report["placements"][0]["local_start"], 1);
    assert_eq!(report["placements"][0]["local_end"], 3);
    assert_eq!(report["cloned_definitions"].as_array().unwrap().len(), 1);
    let project = Project::open(&transition_output).unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    for (frame_number, x) in [(3, 5), (4, 10), (5, 15)] {
        let frame = renderer.render(&project.scene, frame_number).unwrap();
        let pixel = |x: usize, y: usize| -> [u8; 4] {
            frame.rgba[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4]
                .try_into()
                .unwrap()
        };
        assert_eq!(pixel(x, 5), [255, 0, 0, 255]);
        assert_eq!(pixel(5, 21), [255, 0, 0, 255]);
    }
    assert!(
        !Command::new(env!("CARGO_BIN_EXE_rve"))
            .args([
                "apply-instance-rig-cue-transitions",
                source.to_str().unwrap(),
                "--script",
                script.to_str().unwrap(),
                "--output",
                transition_output.to_str().unwrap()
            ])
            .status()
            .unwrap()
            .success()
    );
    fs::remove_dir_all(root).unwrap();
}
