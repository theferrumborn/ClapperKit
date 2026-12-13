//! The standalone authoring CLI shares the output-aware inspection contract.
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn standalone_inspect_uses_output_root_without_overwriting() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = base.join(".tmp").join(format!(
        "motion-standalone-root-{}-{unique}",
        std::process::id()
    ));
    let input_dir = root.join("input");
    let output_dir = root.join("output");
    fs::create_dir_all(&input_dir).unwrap();
    fs::create_dir_all(output_dir.join("assets")).unwrap();
    // Reuse an existing project PNG; no image generation is involved.
    fs::copy(
        base.join("examples/native3d-textured/pattern.png"),
        output_dir.join("assets/pattern.png"),
    )
    .unwrap();
    let input = input_dir.join("motion.json");
    fs::write(&input, serde_json::to_vec(&json!({
      "format_version":1,"name":"standalone","width":80,"height":60,
      "fps":{"numerator":30,"denominator":1},"background":"#101010",
      "theme":{"text":"#ffffff","accent":"#ffb76b","muted":"#888888"},
      "font":{"path":"assets/font.ttf","family":"Test"},
      "assets":[{"id":"photo","kind":"png","path":"assets/pattern.png"}],
      "scenes":[{"id":"one","duration_frames":2,"elements":[
        {"id":"picture","kind":"image","asset":"photo","fit":"contain","x":10,"y":20,"width":40,"height":20}]}]
    })).unwrap()).unwrap();
    let output = output_dir.join("scene.json");
    fs::write(&output, b"sentinel").unwrap();
    let binary = env!("CARGO_BIN_EXE_rve-motion");
    let inspected = Command::new(binary)
        .args([
            "inspect",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        inspected.status.success(),
        "{}",
        String::from_utf8_lossy(&inspected.stderr)
    );
    let report: Value = serde_json::from_slice(&inspected.stdout).unwrap();
    assert!(report["scene_bytes"].as_u64().unwrap() > 0);
    assert_eq!(fs::read(&output).unwrap(), b"sentinel");
    fs::copy(&input, output_dir.join("motion.json")).unwrap();
    // A bare filename has an empty Rust parent and must resolve from the CWD.
    let relative = Command::new(binary)
        .current_dir(&output_dir)
        .args(["inspect", "motion.json", "--output", "scene.json"])
        .output()
        .unwrap();
    assert!(
        relative.status.success(),
        "{}",
        String::from_utf8_lossy(&relative.stderr)
    );
    let default_root = Command::new(binary)
        .current_dir(&output_dir)
        .args(["inspect", "motion.json"])
        .output()
        .unwrap();
    assert!(
        default_root.status.success(),
        "{}",
        String::from_utf8_lossy(&default_root.stderr)
    );
    let duplicate = Command::new(binary)
        .args([
            "inspect",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!duplicate.status.success());
    assert_eq!(fs::read(&output).unwrap(), b"sentinel");
}
