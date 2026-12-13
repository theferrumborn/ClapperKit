//! Exercise published CLI overlay handling, untouched Compiler1 inputs and exclusive output.
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

#[test]
fn concrete_boil_overlay_expands_and_rejects_invalid_or_combined_inputs() {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "cli-boil-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
    fs::create_dir_all(root.join("assets/fonts")).unwrap();
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    fs::copy(
        workspace.join("assets/fonts/NotoSans-Regular.ttf"),
        root.join("assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let definition = workspace.join("presets/recipes/held-ink-v1.json");
    let request = workspace.join("examples/held-ink-recipes/harbor.request.json");
    let overlay = workspace.join("examples/held-ink-recipes/harbor.boil.json");
    let scene = root.join("boiled.json");
    let invoke = |out: &Path, extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(["styles", "compile"])
            .arg(&definition)
            .arg(&request)
            .args(extra)
            .arg("--output")
            .arg(out)
            .output()
            .unwrap()
    };
    let built = invoke(&scene, &["--boil", overlay.to_str().unwrap()]);
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let report: Value = serde_json::from_slice(&built.stdout).unwrap();
    let scene_json: Value = serde_json::from_slice(&fs::read(&scene).unwrap()).unwrap();
    assert_eq!(scene_json["schema_version"], rve_scene::SCHEMA_VERSION);
    assert!(report.get("compiler1_receipt").is_some());
    assert!(report.get("boil_source_hash").is_some());
    assert!(report.get("receipt").is_none());
    assert!(
        scene_json["compositions"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|c| c["layers"].as_array().unwrap())
            .any(|l| l.get("geometry").is_some())
    );
    let old = fs::read(&scene).unwrap();
    assert!(
        !invoke(&scene, &["--boil", overlay.to_str().unwrap()])
            .status
            .success()
    );
    assert_eq!(fs::read(&scene).unwrap(), old);
    let plain = root.join("plain.json");
    assert!(invoke(&plain, &[]).status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(plain).unwrap()).unwrap()["schema_version"],
        rve_scene::SCHEMA_VERSION
    );
    let mut invalid: Value = serde_json::from_slice(&fs::read(&overlay).unwrap()).unwrap();
    invalid["bindings"][0]["member_path"] = json!(["missing"]);
    let invalid_path = root.join("invalid.json");
    fs::write(&invalid_path, serde_json::to_vec(&invalid).unwrap()).unwrap();
    let rejected = root.join("rejected.json");
    assert!(
        !invoke(&rejected, &["--boil", invalid_path.to_str().unwrap()])
            .status
            .success()
    );
    assert!(!rejected.exists());
    let combined = root.join("combined.json");
    assert!(
        !invoke(
            &combined,
            &[
                "--boil",
                invalid_path.to_str().unwrap(),
                "--timing",
                "missing.json"
            ]
        )
        .status
        .success()
    );
    assert!(!combined.exists());
    let timing_path = root.join("timing.json");
    fs::write(&timing_path, serde_json::to_vec(&json!({"timing_version":1,"bindings":[{
        "role_path":["buoy","held-wake"],"start":{"type":"event","name":"start"},"end":{"type":"event","name":"end"}}]})).unwrap()).unwrap();
    let mut old_request: Value = serde_json::from_slice(&fs::read(&request).unwrap()).unwrap();
    old_request["timeline"]["events"] = json!({"start":10,"end":80});
    let old_request_path = root.join("old-request.json");
    fs::write(&old_request_path, serde_json::to_vec(&old_request).unwrap()).unwrap();
    let mut next_request = old_request.clone();
    next_request["timeline"]["events"]["end"] = json!(140);
    let next_request_path = root.join("next-request.json");
    fs::write(
        &next_request_path,
        serde_json::to_vec(&next_request).unwrap(),
    )
    .unwrap();
    let timed_scene = root.join("timed.json");
    let timed = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["styles", "compile"])
        .arg(&definition)
        .arg(&old_request_path)
        .arg("--boil")
        .arg(&overlay)
        .arg("--timing")
        .arg(&timing_path)
        .arg("--output")
        .arg(&timed_scene)
        .output()
        .unwrap();
    assert!(
        timed.status.success(),
        "{}",
        String::from_utf8_lossy(&timed.stderr)
    );
    let timed_report: Value = serde_json::from_slice(&timed.stdout).unwrap();
    assert!(timed_report.get("timing_source_hash").is_some());
    let report_path = root.join("report.json");
    fs::write(&report_path, &timed.stdout).unwrap();
    let replaced = root.join("replaced.json");
    let recompose = |current: &Path, output: &Path, report: &Path| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(["styles", "recompose"])
            .arg(&definition)
            .arg(&old_request_path)
            .arg(report)
            .arg(current)
            .arg(&definition)
            .arg(&next_request_path)
            .arg("--old-boil")
            .arg(&overlay)
            .arg("--new-boil")
            .arg(&overlay)
            .arg("--old-timing")
            .arg(&timing_path)
            .arg("--new-timing")
            .arg(&timing_path)
            .arg("--output")
            .arg(output)
            .output()
            .unwrap()
    };
    let result = recompose(&timed_scene, &replaced, &report_path);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let result_report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_ne!(result_report["scene_digest"], timed_report["scene_digest"]);
    let mut edited: Value = serde_json::from_slice(&fs::read(&timed_scene).unwrap()).unwrap();
    edited["name"] = json!("manual edit");
    let edited_path = root.join("edited.json");
    fs::write(&edited_path, serde_json::to_vec(&edited).unwrap()).unwrap();
    let refused = root.join("refused.json");
    assert!(
        !recompose(&edited_path, &refused, &report_path)
            .status
            .success()
    );
    assert!(!refused.exists());
    let mut forged = timed_report;
    forged["boil_source_hash"] = json!("forged");
    let forged_path = root.join("forged.json");
    fs::write(&forged_path, serde_json::to_vec(&forged).unwrap()).unwrap();
    assert!(
        !recompose(&timed_scene, &refused, &forged_path)
            .status
            .success()
    );
    assert!(!refused.exists());
    fs::remove_dir_all(root).unwrap();
}
