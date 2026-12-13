//! The real CLI maps a cue to an existing rig and publishes a playable scene.
use rve_project::Project;
use rve_render::{Backend, Renderer};
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

fn run(args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn cue_timed_root_rig_moves_at_the_first_frame_after_the_authored_sample() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "rig-cue-cli-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir_all(&root).unwrap();
    // The only sound is an independently authored four-sample half-scale pulse.
    let mut wav = Vec::new();
    let samples = 16_016u32;
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + samples * 2).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&48_000u32.to_le_bytes());
    wav.extend_from_slice(&96_000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(samples * 2).to_le_bytes());
    for i in 0..samples {
        wav.extend_from_slice(
            &(if (1602..1606).contains(&i) {
                16384i16
            } else {
                0
            })
            .to_le_bytes(),
        );
    }
    fs::write(root.join("pulse.wav"), &wav).unwrap();
    let scene = json!({"schema_version":8,"name":"Cue rig","width":64,"height":64,
        "fps":{"numerator":30000,"denominator":1001},"duration_frames":10,
        "background":[0,0,0,1],"fonts":[],
        "audio":{"sample_rate":48000,"channels":1,"assets":[{"id":"pulse","path":"pulse.wav"}],
            "tracks":[{"id":"pulse","asset":"pulse","start_frame":0,"end_frame":10,"channel_map":[[1]]}],
            "word_cues":[{"text":"go","start_sample":1602,"end_sample":1606}]},
        "rig":{"bones":[{"id":"root"}],"poses":[{"id":"idle","bones":[]},
            {"id":"move","bones":[{"bone":"root","delta":{"x":20}}]}],"expressions":[],
            "playback":{"poses":[{"frame":0,"value":"idle","easing":{"type":"step"}}],"expressions":[]}},
        "layers":[{"id":"actor","content":{"type":"rect","width":8,"height":8},
            "transform":{"x":4,"y":8},"color":[1,0,0,1],"rig_attachment":{"bone":"root"}}]});
    let source = root.join("scene.json");
    let script = root.join("acting.json");
    let output = root.join("applied.json");
    fs::write(&source, serde_json::to_vec_pretty(&scene).unwrap()).unwrap();
    fs::write(
        &script,
        serde_json::to_vec(
            &json!({"version":1,"actions":[{"cue_index":0,"boundary":"start","pose":"move"}]}),
        )
        .unwrap(),
    )
    .unwrap();
    let report = run(&[
        "apply-rig-cues",
        source.to_str().unwrap(),
        "--script",
        script.to_str().unwrap(),
        "--output",
        output.to_str().unwrap(),
    ]);
    assert_eq!(report["placements"][0]["sample"], 1602);
    assert_eq!(report["placements"][0]["frame"], 2);
    let project = Project::open(&output).unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let first = renderer.render(&project.scene, 1).unwrap();
    let second = renderer.render(&project.scene, 2).unwrap();
    let pixel = |frame: &rve_render::Frame, x: usize, y: usize| -> [u8; 4] {
        frame.rgba[(y * 64 + x) * 4..(y * 64 + x) * 4 + 4]
            .try_into()
            .unwrap()
    };
    assert_eq!(pixel(&first, 6, 10), [255, 0, 0, 255]);
    assert_eq!(pixel(&first, 26, 10), [0, 0, 0, 255]);
    assert_eq!(pixel(&second, 6, 10), [0, 0, 0, 255]);
    assert_eq!(pixel(&second, 26, 10), [255, 0, 0, 255]);
    // The CLI publishes exclusively, even when the same script is requested twice.
    assert!(
        !Command::new(env!("CARGO_BIN_EXE_rve"))
            .args([
                "apply-rig-cues",
                source.to_str().unwrap(),
                "--script",
                script.to_str().unwrap(),
                "--output",
                output.to_str().unwrap()
            ])
            .status()
            .unwrap()
            .success()
    );
    // The additive transition command keeps the source pose at the cue, then blends.
    fs::write(
        &script,
        serde_json::to_vec(&json!({"version":2,"actions":[
            {"cue_index":0,"boundary":"end","duration_frames":4,"pose":"move"}
        ]}))
        .unwrap(),
    )
    .unwrap();
    let smooth = root.join("smooth.json");
    let args = [
        "apply-rig-cue-transitions",
        source.to_str().unwrap(),
        "--script",
        script.to_str().unwrap(),
        "--output",
        smooth.to_str().unwrap(),
    ];
    let report = run(&args);
    assert_eq!(report["placements"][0]["start_frame"], 2);
    assert_eq!(report["placements"][0]["end_frame"], 6);
    let smooth_project = Project::open(&smooth).unwrap();
    let mut smooth_renderer = Renderer::new_with_inputs(
        &smooth_project.scene,
        smooth_project.render_inputs.clone(),
        Backend::Cpu,
    )
    .unwrap();
    for frame in [1, 2] {
        assert_eq!(
            pixel(
                &smooth_renderer
                    .render(&smooth_project.scene, frame)
                    .unwrap(),
                6,
                10
            ),
            [255, 0, 0, 255]
        );
    }
    assert_eq!(
        pixel(
            &smooth_renderer.render(&smooth_project.scene, 4).unwrap(),
            16,
            10
        ),
        [255, 0, 0, 255]
    );
    assert_eq!(
        pixel(
            &smooth_renderer.render(&smooth_project.scene, 6).unwrap(),
            26,
            10
        ),
        [255, 0, 0, 255]
    );
    let published = fs::read(&smooth).unwrap();
    assert!(
        !Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(args)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(fs::read(&smooth).unwrap(), published);
    // A late invalid action cannot publish the earlier successful transition.
    fs::write(
        &script,
        serde_json::to_vec(&json!({"version":2,"actions":[
            {"cue_index":0,"boundary":"start","duration_frames":2,"pose":"move"},
            {"cue_index":0,"boundary":"end","offset_frames":5,"duration_frames":3,"pose":"idle"}
        ]}))
        .unwrap(),
    )
    .unwrap();
    let rejected = root.join("rejected.json");
    assert!(
        !Command::new(env!("CARGO_BIN_EXE_rve"))
            .args([
                "apply-rig-cue-transitions",
                source.to_str().unwrap(),
                "--script",
                script.to_str().unwrap(),
                "--output",
                rejected.to_str().unwrap()
            ])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(!rejected.exists());
    // Version 3 anticipates the selected boundary and reaches the pose at it.
    fs::write(
        &script,
        serde_json::to_vec(&json!({"version":3,"actions":[
            {"cue_index":0,"boundary":"start","offset_frames":1,"duration_frames":2,"pose":"move"}
        ]}))
        .unwrap(),
    )
    .unwrap();
    let arrival = root.join("arrival.json");
    let report = run(&[
        "apply-rig-cue-transitions",
        source.to_str().unwrap(),
        "--script",
        script.to_str().unwrap(),
        "--output",
        arrival.to_str().unwrap(),
    ]);
    assert_eq!(report["placements"][0]["sample"], 1602);
    assert_eq!(report["placements"][0]["start_frame"], 1);
    assert_eq!(report["placements"][0]["end_frame"], 3);
    let arrival_project = Project::open(&arrival).unwrap();
    let mut arrival_renderer = Renderer::new_with_inputs(
        &arrival_project.scene,
        arrival_project.render_inputs.clone(),
        Backend::Cpu,
    )
    .unwrap();
    assert_eq!(
        pixel(
            &arrival_renderer.render(&arrival_project.scene, 2).unwrap(),
            16,
            10
        ),
        [255, 0, 0, 255]
    );
    assert_eq!(
        pixel(
            &arrival_renderer.render(&arrival_project.scene, 3).unwrap(),
            26,
            10
        ),
        [255, 0, 0, 255]
    );
    run(&[
        "render",
        output.to_str().unwrap(),
        "--output",
        root.join("video.mp4").to_str().unwrap(),
        "--audio-output",
        root.join("audio.wav").to_str().unwrap(),
        "--sync-manifest",
        root.join("sync.json").to_str().unwrap(),
        "--backend",
        "cpu",
        "--threads",
        "1",
        "--no-frame-cache",
    ]);
    if std::env::var_os("RVE_KEEP_RIG_CUES_TEST").is_some() {
        println!("{}", root.display());
    } else {
        fs::remove_dir_all(root).unwrap();
    }
}
