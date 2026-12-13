use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

fn sandbox() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    // The SSD wrapper places TMPDIR and all export artifacts on KIOXIA.
    let root = std::env::temp_dir().join(format!(
        "rve-batch-cli-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&root).unwrap();
    root
}

#[test]
fn opt_in_batch_flushes_before_successful_cli_bundle_publication() {
    let root = sandbox();
    let scene = root.join("scene.json");
    fs::write(&scene, serde_json::to_vec(&json!({"schema_version":2,"name":"batch CLI",
        "width":32,"height":32,"fps":{"numerator":30,"denominator":1},"duration_frames":3,
        "background":[0,0,0,1],"fonts":[],"layers":[{"id":"dot",
        "content":{"type":"circle","radius":4},"color":[1,0,0,1],
        "animations":[{"property":"x","keyframes":[{"frame":0,"value":4},{"frame":2,"value":24}]}]}]})).unwrap()).unwrap();
    let output = root.join("result.mp4");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "render",
            scene.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--cache-batch-size",
            "8",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let response: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(response["cache_batch_size"], 8);
    assert!(fs::metadata(&output).unwrap().len() > 0);
    // The final partial batch must be durable when a successful bundle is reported.
    assert_eq!(
        fs::read_dir(root.join(".rve/cache"))
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "rgba"))
            .count(),
        3
    );
    let invalid = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "render",
            scene.to_str().unwrap(),
            "--output",
            root.join("invalid.mp4").to_str().unwrap(),
            "--no-frame-cache",
            "--cache-batch-size",
            "8",
        ])
        .output()
        .unwrap();
    assert!(!invalid.status.success());
    assert!(!root.join("invalid.mp4").exists());
    fs::remove_dir_all(root).unwrap();
}
