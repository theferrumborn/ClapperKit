//! The optional eased scan reports the first integer crossing on the root clock.
use std::{fs, process::Command};

#[test]
fn eased_vector_cues_are_opt_in_and_use_the_existing_audio_clock() {
    let root = std::env::temp_dir().join(format!("rve-eased-cues-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let path = root.join("scene.json");
    let scene = serde_json::json!({"schema_version":4,"name":"eased line","width":64,"height":64,
        "fps":{"numerator":30000,"denominator":1001},"duration_frames":120,"background":[0,0,0,1],"fonts":[],
        "layers":[{"id":"trace","content":{"type":"vector","shape":{"source":{"type":"inline","path":{"commands":[
            {"type":"move","to":[0,0]},{"type":"line","to":[4,0]},{"type":"line","to":[5,0]}]}},
            "fill":false,"stroke":{"width":1},"reveal":{"keyframes":[
                {"frame":10,"range":{"start":0,"end":0},"easing":{"type":"bounce"}},
                {"frame":110,"range":{"start":0,"end":1}}]}}},"color":[1,1,1,1]}]});
    fs::write(&path, serde_json::to_vec(&scene).unwrap()).unwrap();
    let binary = env!("CARGO_BIN_EXE_rve");
    let legacy = Command::new(binary)
        .args(["vector-cues", path.to_str().unwrap(), "--layer", "trace"])
        .output()
        .unwrap();
    // Existing invocations still reject non-linear reveal tracks.
    assert!(!legacy.status.success());
    let output = Command::new(binary)
        .args([
            "vector-cues",
            path.to_str().unwrap(),
            "--layer",
            "trace",
            "--scan-easing",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["crossing_search"], "bounded_integer_scan");
    let parsed = rve_scene::parse_scene_bytes(&serde_json::to_vec(&scene).unwrap()).unwrap();
    let rve_scene::Content::Vector { shape } = &parsed.layers[0].content else {
        panic!("expected vector")
    };
    for mark in report["landmarks"].as_array().unwrap() {
        let fraction = mark["fraction"].as_f64().unwrap();
        let expected = (10..=110)
            .find(|frame| shape.reveal_at(*frame).end >= fraction)
            .unwrap();
        assert_eq!(mark["frame"], expected);
        assert_eq!(
            mark["sample"],
            parsed.fps.frame_ticks_floor(expected, 48_000).unwrap()
        );
    }
    fs::remove_dir_all(root).unwrap();
}
