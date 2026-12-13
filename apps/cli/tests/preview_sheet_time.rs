//! Timestamp-selected sheets must preserve ordering and exact frame semantics.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn run(scene: &Path, output: &Path, arguments: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("preview-sheet")
        .arg(scene)
        .args(arguments)
        .arg("--output")
        .arg(output)
        .output()
        .unwrap()
}

#[test]
fn timestamps_match_ordered_frames_and_invalid_requests_preserve_output() {
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp");
    fs::create_dir_all(&parent).unwrap();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = parent.join(format!("preview-sheet-time-{}-{nonce}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let scene = root.join("scene.json");
    let original = serde_json::to_vec(&json!({"schema_version":2,"name":"time sheet",
        "width":16,"height":16,"fps":{"numerator":30000,"denominator":1001},
        "duration_frames":60,"background":[0,0,0,1],"fonts":[],"layers":[{
        "id":"dot","content":{"type":"circle","radius":2},"color":[1,0,0,1],
        "transform":{"x":3,"y":8},"animations":[{"property":"x","keyframes":[
        {"frame":0,"value":3},{"frame":59,"value":13}]}]}]}))
    .unwrap();
    fs::write(&scene, &original).unwrap();
    let times = root.join("times.png");
    let result = run(
        &scene,
        &times,
        &[
            "--time",
            "1001/30000",
            "--time",
            "0.033366",
            "--time",
            "1001/30000",
            "--time",
            "2.001999",
            "--columns",
            "2",
        ],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["frames"], json!([1, 0, 1, 59]));
    assert_eq!(
        report["times_seconds"][0],
        json!({"numerator":1001,"denominator":30000})
    );
    assert_eq!(report["time_selection_policy"], "floor-to-containing-frame");
    let frames = root.join("frames.png");
    let result = run(
        &scene,
        &frames,
        &[
            "--frame",
            "1",
            "--frame",
            "0",
            "--frame",
            "1",
            "--frame",
            "59",
            "--columns",
            "2",
        ],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let frame_report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert!(frame_report.get("times_seconds").is_none());
    assert!(frame_report.get("time_selection_policy").is_none());
    assert_eq!(fs::read(&times).unwrap(), fs::read(&frames).unwrap());
    // Rejected selectors must not replace an existing destination.
    for args in [
        vec!["--time", "2.002"],
        vec!["--time", "1/0"],
        vec!["--time", "0", "--frame", "0"],
        vec!["--time", "18446744073709551616"],
        vec![],
    ] {
        let output = root.join("protected.png");
        fs::write(&output, b"protected").unwrap();
        assert!(!run(&scene, &output, &args).status.success(), "{args:?}");
        assert_eq!(fs::read(&output).unwrap(), b"protected");
    }
    let too_many: Vec<&str> = std::iter::repeat_n(["--time", "0"], 17).flatten().collect();
    let no_output = root.join("many.png");
    assert!(!run(&scene, &no_output, &too_many).status.success());
    assert!(!no_output.exists());
    assert_eq!(fs::read(scene).unwrap(), original);
    fs::remove_dir_all(root).unwrap();
}
