//! Verify the read-only caption timing report through the real CLI.
use std::{fs, path::Path, process::Command};

#[test]
fn caption_reading_reports_authored_hold_and_rejects_invalid_limit() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let layout = base.join("examples/caption-sequence/windows.layout.json");
    let request = base.join("examples/caption-sequence/windows.request.json");
    let original_layout = fs::read(&layout).unwrap();
    let original_request = fs::read(&request).unwrap();
    let run = |limit: &str| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .args([
                "styles",
                "caption-reading",
                layout.to_str().unwrap(),
                request.to_str().unwrap(),
                "--max-scalars-per-second",
                limit,
            ])
            .output()
            .unwrap()
    };
    let result = run("36");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["estimates"].as_array().unwrap().len(), 4);
    assert_eq!(report["estimates"][0]["unicode_scalars"], 17);
    assert_eq!(report["estimates"][0]["hold_frames"], 14);
    assert_eq!(
        report["estimates"][0]["exceeds_max_scalars_per_second"],
        true
    );
    assert!(!run("0").status.success());
    // Inspection must not alter either authored input.
    assert_eq!(fs::read(layout).unwrap(), original_layout);
    assert_eq!(fs::read(request).unwrap(), original_request);
}

#[test]
fn optional_grapheme_report_preserves_the_legacy_scalar_fields() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let layout = base.join("examples/caption-sequence/windows.layout.json");
    let source = base.join("examples/caption-sequence/windows.request.json");
    let root = base
        .join(".tmp")
        .join(format!("caption-graphemes-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let mut request: serde_json::Value =
        serde_json::from_slice(&fs::read(&source).unwrap()).unwrap();
    request["content"]["text"]["a"] = "e\u{301} אב".into();
    let path = root.join("request.json");
    fs::write(&path, serde_json::to_vec(&request).unwrap()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "styles",
            "caption-reading",
            layout.to_str().unwrap(),
            path.to_str().unwrap(),
            "--max-scalars-per-second",
            "10",
            "--max-graphemes-per-second",
            "9",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["estimates"][0]["unicode_scalars"], 5);
    assert_eq!(report["estimates"][0]["grapheme_clusters"], 4);
    assert_eq!(report["max_graphemes_per_second"], 9);
    // Default responses remain byte-shape compatible and do not include the extra metric.
    let legacy = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "styles",
            "caption-reading",
            layout.to_str().unwrap(),
            path.to_str().unwrap(),
            "--max-scalars-per-second",
            "10",
        ])
        .output()
        .unwrap();
    assert!(legacy.status.success());
    let legacy: serde_json::Value = serde_json::from_slice(&legacy.stdout).unwrap();
    assert!(legacy.get("max_graphemes_per_second").is_none());
    assert!(legacy["estimates"][0].get("grapheme_clusters").is_none());
    fs::remove_dir_all(root).unwrap();
}
