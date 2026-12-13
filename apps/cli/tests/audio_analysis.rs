//! Public CLI analysis uses the actual captured scene mix and reports bounded prefixes.
use std::{path::Path, process::Command};

#[test]
fn analyzes_real_mixed_scene_and_rejects_invalid_budgets_before_opening() {
    let scene = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/bauhaus-recipes/primary.scene.json");
    let run = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("analyze-audio")
            .arg(&scene)
            .args(extra)
            .output()
            .unwrap()
    };
    let prefix = run(&["--max-samples", "10000"]);
    assert!(
        prefix.status.success(),
        "{}",
        String::from_utf8_lossy(&prefix.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&prefix.stdout).unwrap();
    assert_eq!(value["analysis"]["total_samples"], 480_000);
    assert_eq!(value["analysis"]["analyzed_samples"], 10_000);
    assert_eq!(value["analysis"]["complete"], false);
    assert_eq!(value["analysis"]["onset_count"], 0);
    assert_eq!(value["analysis"]["rms"][0], 0.0);
    let full = run(&[]);
    assert!(
        full.status.success(),
        "{}",
        String::from_utf8_lossy(&full.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&full.stdout).unwrap();
    assert_eq!(value["analysis"]["complete"], true);
    assert_eq!(value["analysis"]["analyzed_samples"], 480_000);
    assert_eq!(value["analysis"]["peak"][0], 0.5);
    assert!(value["analysis"]["onset_count"].as_u64().unwrap() > 0);
    // Budget errors are returned before trying to open even a nonexistent scene.
    let bad = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["analyze-audio", "/no/such/scene", "--max-samples", "0"])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("analysis requires"));
}
