//! Actual CLI behavior for one sharp color boundary and a neutral control.
use std::{fs, path::Path, process::Command};

#[test]
fn scene_chroma_diagnostic_identifies_odd_color_boundary() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "chroma-cli-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("scene.json");
    let mut scene = serde_json::json!({"schema_version":3,"name":"chroma", "width":32,"height":32,
        "fps":{"numerator":30,"denominator":1}, "duration_frames":2,"background":[1,0,0,1],"fonts":[],
        "layers":[{"id":"blue", "content":{"type":"rect","width":17,"height":32,"radius":0},
            "color":[0,0,1,1],"transform":{"x":15,"y":0,"scale_x":1,"scale_y":1,"rotation_degrees":0,"opacity":1},
            "animations":[],"start_frame":0,"end_frame":2}]});
    let call = || {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("analyze-chroma")
            .arg(&path)
            .args(["--frame", "0"])
            .output()
            .unwrap()
    };
    fs::write(&path, serde_json::to_vec(&scene).unwrap()).unwrap();
    let result = call();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(
        report["scope"],
        "descriptive-chroma-variation-not-an-encoded-quality-prediction"
    );
    assert_eq!(report["threshold_is_acceptance_limit"], false);
    assert!(
        report["within_cell"]["cells_above_threshold"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert!(report["within_cell"]["top_cells"].as_array().unwrap().len() <= 12);
    // Neutral varying luminance has no chroma variation despite brightness edges.
    scene["background"] = serde_json::json!([0, 0, 0, 1]);
    scene["layers"][0]["color"] = serde_json::json!([1, 1, 1, 1]);
    fs::write(&path, serde_json::to_vec(&scene).unwrap()).unwrap();
    let result = call();
    assert!(result.status.success());
    let neutral: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(neutral["within_cell"]["cells_above_threshold"], 0);
    let invalid = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("analyze-chroma")
        .arg(&path)
        .args(["--frame", "0", "--threshold-chroma-codes", "NaN"])
        .output()
        .unwrap();
    assert!(!invalid.status.success());
    // Reject a scene exceeding the pixel budget rather than allocating a render target.
    scene["width"] = 4098.into();
    scene["height"] = 4096.into();
    fs::write(&path, serde_json::to_vec(&scene).unwrap()).unwrap();
    assert!(!call().status.success());
    fs::remove_dir_all(root).unwrap();
}
