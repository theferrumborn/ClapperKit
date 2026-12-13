//! Public CLI authoring, inspection and cache reuse for an original reusable rig.

use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "cli-rig-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn rve(args: &[&str], success: bool) -> Value {
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        result.status.success(),
        success,
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(if success {
        &result.stdout
    } else {
        &result.stderr
    })
    .unwrap()
}

#[test]
fn authored_rig_inspection_migration_schema_and_repeated_preview_use_shared_operations() {
    let root = Root::new();
    let path = root.0.join("scene.json");
    let arg = path.to_str().unwrap();
    let mut document = json!({"schema_version":8,"name":"Original CLI rig proof","width":64,"height":48,
        "fps":{"numerator":30,"denominator":1},"duration_frames":4,"background":[0,0,0,0],"fonts":[],
        "layers":[{"id":"instance","color":[1,1,1,1],"transform":{"x":4,"y":4},
            "content":{"type":"composition","composition":"character"},
            "rig_playback":{"poses":[{"frame":0,"value":"neutral"}]}}],
        "compositions":[{"id":"character","width":32,"height":32,"duration_frames":4,"background":[0,0,0,0],
            "rig":{"bones":[{"id":"root","rest":{"x":4,"y":4}},
                    {"id":"hand","parent":"root","rest":{"x":10}}],
                "poses":[{"id":"neutral","bones":[]},{"id":"shifted","bones":[{"bone":"root","delta":{"x":8}}]}],
                "expressions":[],"playback":{}},
            "layers":[{"id":"body","color":[0.2,0.8,0.3,1],"rig_attachment":{"bone":"root"},
                    "content":{"type":"rect","width":8,"height":8}},
                {"id":"hand-art","color":[1,0.3,0.1,1],"rig_attachment":{"bone":"hand"},
                    "content":{"type":"circle","radius":3}}]}]});
    fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
    assert_eq!(rve(&["validate", arg], true)["schema_version"], 8);
    let info = rve(&["inspect", arg], true);
    assert_eq!(info["root_rig"], Value::Null);
    assert_eq!(info["rig_definitions"], 1);
    assert_eq!(info["declared_bones"], 2);
    assert_eq!(info["rig_attachment_layers"], 2);
    assert_eq!(info["rig_playback_layers"], 1);
    let output = root.0.join("frame.png");
    let output_arg = output.to_str().unwrap();
    let first = rve(
        &["preview", arg, "--frame", "0", "--output", output_arg],
        true,
    );
    let pixels = fs::read(&output).unwrap();
    assert_eq!(
        rve(
            &["preview", arg, "--frame", "0", "--output", output_arg],
            true
        )["cache_hit"],
        true
    );
    document["layers"][0]["rig_playback"]["poses"][0]["value"] = json!("shifted");
    fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
    let moved = rve(
        &["preview", arg, "--frame", "0", "--output", output_arg],
        true,
    );
    assert_ne!(first["cache_key"], moved["cache_key"]);
    assert_ne!(pixels, fs::read(&output).unwrap());
    let schema = rve(&["schema", "--version", "8"], true);
    assert!(schema["properties"].get("rig").is_some());
    assert!(
        schema["$defs"]["Layer"]["properties"]
            .get("rig_attachment")
            .is_some()
    );
    assert!(
        rve(&["schema", "--version", "7"], true)["properties"]
            .get("rig")
            .is_none()
    );
    let mut root_document = document.clone();
    root_document["rig"] = root_document["compositions"][0]["rig"].take();
    root_document["layers"] = root_document["compositions"][0]["layers"].take();
    root_document
        .as_object_mut()
        .unwrap()
        .remove("compositions");
    let root_path = root.0.join("root-rig.json");
    fs::write(&root_path, serde_json::to_vec(&root_document).unwrap()).unwrap();
    // Root inspection stays a bounded declaration summary; the opt-in document API carries palettes.
    let summary = rve(&["inspect", root_path.to_str().unwrap()], true);
    assert_eq!(
        summary["root_rig"],
        json!({"bones":2,"poses":2,"expressions":0})
    );
    assert_eq!(summary["declared_bones"], 2);
    assert_eq!(summary["rig_definitions"], 0);
    // An invalid attachment cannot create an output, even after a prior preview populated the cache.
    document["compositions"][0]["layers"][0]["rig_attachment"]["bone"] = json!("missing");
    fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
    let rejected = root.0.join("rejected.png");
    assert!(
        rve(
            &[
                "preview",
                arg,
                "--frame",
                "0",
                "--output",
                rejected.to_str().unwrap()
            ],
            false
        )["error"]
            .is_object()
    );
    assert!(!rejected.exists());
}
