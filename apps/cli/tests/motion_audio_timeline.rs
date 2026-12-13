//! Exercise authored motion audio through the real project capture and mixer.
use rve_audio::AudioSource;
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn motion_audio_timeline_mixes_and_invalid_timelines_fail_before_output() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = base
        .join(".tmp")
        .join(format!("motion-audio-{}-{unique}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    // Reuse existing WAV and font bytes; this test renders no video.
    fs::copy(
        base.join("examples/agent-motion-demo/pulse.wav"),
        root.join("pulse.wav"),
    )
    .unwrap();
    fs::copy(
        base.join("examples/collage-cutout/assets/fonts/NotoSans-Regular.ttf"),
        root.join("font.ttf"),
    )
    .unwrap();
    let mut motion = json!({
      "format_version":1,"name":"motion audio","width":64,"height":64,
      "fps":{"numerator":30,"denominator":1},"background":"#101010",
      "theme":{"text":"#ffffff","accent":"#ffb76b","muted":"#888888"},
      "font":{"path":"font.ttf","family":"Noto Sans"},
      "variables":[{"id":"volume","type":"number","default":0.75}],
      "bindings":[{"pointer":"/audio_timeline/tracks/0/gain","variable":"volume"}],
      "audio_timeline":{"sample_rate":44100,"channels":2,"assets":[{"id":"pulse","path":"pulse.wav"}],
        "tracks":[{"id":"main","asset":"pulse","start_frame":0,"end_frame":30,"gain":0.5,"channel_map":[[1,0],[0,1]]},
                  {"id":"echo","asset":"pulse","start_frame":15,"end_frame":45,"gain":0.25,"channel_map":[[1,0],[0,1]]}]},
      "scenes":[{"id":"intro","duration_frames":60,"elements":[{"id":"box","kind":"rect","x":0,"y":0,"width":8,"height":8}]}]
    });
    let input = root.join("motion.json");
    let output = root.join("scene.json");
    let variables = root.join("variables.json");
    fs::write(&variables, br#"{"volume":0.5}"#).unwrap();
    fs::write(&input, serde_json::to_vec(&motion).unwrap()).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(args)
            .output()
            .unwrap()
    };
    let result = run(&[
        "motion",
        "compile",
        input.to_str().unwrap(),
        "--output",
        output.to_str().unwrap(),
        "--variables",
        variables.to_str().unwrap(),
    ]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let document: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
    assert_eq!(document["audio"]["tracks"].as_array().unwrap().len(), 2);
    assert_eq!(document["audio"]["tracks"][0]["gain"].as_f64(), Some(0.5));
    let project = rve_project::Project::open(&output).unwrap();
    let mut one_scene = project.scene.clone();
    one_scene.audio.as_mut().unwrap().tracks.pop();
    let mut both = project
        .audio_inputs
        .timeline_source(&project.scene)
        .unwrap();
    let mut one = project.audio_inputs.timeline_source(&one_scene).unwrap();
    assert_eq!(both.total_samples(), 88_200);
    // Before frame 15 only the first track is active; thereafter the second adds signal.
    for _ in 0..5 {
        let left = both.read_block(4410).unwrap().unwrap();
        let right = one.read_block(4410).unwrap().unwrap();
        assert_eq!(left.samples, right.samples);
    }
    let left = both.read_block(4096).unwrap().unwrap();
    let right = one.read_block(4096).unwrap().unwrap();
    assert!(
        left.samples
            .iter()
            .zip(&right.samples)
            .any(|(a, b)| (a - b).abs() > 1e-5)
    );
    // Negative cases exercise timeline validation, rather than a missing binding target.
    motion.as_object_mut().unwrap().remove("variables");
    motion.as_object_mut().unwrap().remove("bindings");
    for (index, bad) in [
        json!({"sample_rate":44100,"channels":2,"assets":[{"id":"pulse","path":"../secret.wav"}],"tracks":[]}),
        json!({"sample_rate":44100,"channels":2,"assets":[],"tracks":[{"id":"bad","asset":"missing","start_frame":0,"end_frame":1,"channel_map":[[1,0],[0,1]]}]}),
        json!({"sample_rate":44100,"channels":2,"assets":[{"id":"pulse","path":"pulse.wav"}],"tracks":[{"id":"bad","asset":"pulse","start_frame":0,"end_frame":61,"channel_map":[[1,0],[0,1]]}]}),
    ].into_iter().enumerate() {
        motion["audio_timeline"] = bad;
        fs::write(&input, serde_json::to_vec(&motion).unwrap()).unwrap();
        let path = root.join(format!("bad-{index}.json"));
        let result = run(&["motion", "compile", input.to_str().unwrap(), "--output", path.to_str().unwrap()]);
        assert!(!result.status.success(), "invalid audio timeline {index} must fail");
        assert!(!path.exists());
    }
}
