//! Exercise exact timestamp-to-frame selection through the actual preview CLI.

use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};

fn invoke(scene: &std::path::Path, output: &std::path::Path, selection: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("preview")
        .arg(scene)
        .args(selection)
        .arg("--output")
        .arg(output)
        .arg("--no-cache")
        .output()
        .unwrap()
}

#[test]
fn preview_time_matches_frame_at_fractional_fps_and_rejects_invalid_selection() {
    // Keep the fixture under the workspace independently of host TMPDIR defaults.
    let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.tmp");
    fs::create_dir_all(&parent).unwrap();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = parent.join(format!("preview-time-{}-{nonce}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let scene = root.join("scene.json");
    let bytes = serde_json::to_vec(&json!({"schema_version":2,"name":"exact time preview",
        "width":32,"height":16,"fps":{"numerator":30000,"denominator":1001},
        "duration_frames":60,"background":[0,0,0,1],"fonts":[],
        "layers":[{"id":"marker","content":{"type":"circle","radius":3},
            "color":[1,0,0,1],"transform":{"x":5,"y":8},
            "animations":[{"property":"x","keyframes":[{"frame":0,"value":5},{"frame":59,"value":27}]}]}]})).unwrap();
    fs::write(&scene, &bytes).unwrap();
    let original = invoke(&scene, &root.join("frame1.png"), &["--frame", "1"]);
    assert!(
        original.status.success(),
        "{}",
        String::from_utf8_lossy(&original.stderr)
    );
    let original_report: Value = serde_json::from_slice(&original.stdout).unwrap();
    for (name, time, frame) in [
        ("rational", "1001/30000", 1),
        ("before", "0.033366", 0),
        ("after", "0.033367", 1),
        ("last", "2.001999", 59),
    ] {
        let path = root.join(format!("{name}.png"));
        let result = invoke(&scene, &path, &["--time", time]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(report["frame"], frame);
        assert_eq!(report["time_selection_policy"], "floor-to-containing-frame");
        let expected = root.join(format!("expected-{name}.png"));
        let direct = invoke(&scene, &expected, &["--frame", &frame.to_string()]);
        assert!(direct.status.success());
        assert_eq!(fs::read(path).unwrap(), fs::read(expected).unwrap());
        // Process-scoped provenance intentionally makes keys differ across CLI invocations.
        if frame == 1 && !rve_render::renderer_fingerprint_is_process_scoped() {
            assert_eq!(report["cache_key"], original_report["cache_key"]);
        }
    }
    assert!(original_report.get("time_seconds").is_none());
    for (index, selection) in [
        vec!["--time", "2.002"],
        vec!["--time", "NaN"],
        vec!["--time", "1/0"],
        vec!["--frame", "1", "--time", "0"],
        vec![],
    ]
    .iter()
    .enumerate()
    {
        let output = root.join(format!("invalid-{index}.png"));
        let rejected = invoke(&scene, &output, selection);
        assert!(!rejected.status.success(), "{selection:?}");
        assert!(!output.exists());
        assert_eq!(fs::read(&scene).unwrap(), bytes);
    }
    fs::remove_dir_all(root).unwrap();
}
