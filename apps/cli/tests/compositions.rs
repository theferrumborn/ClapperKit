// Public-process coverage for v5 admission, nested pixels, cache dependencies and explicit migration.
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

fn root() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "cli-compositions-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
    fs::create_dir_all(&root).unwrap();
    root
}

fn rve(args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn fails(args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    serde_json::from_slice(&output.stderr).unwrap()
}

fn document() -> Value {
    json!({"schema_version":5,"name":"Original CLI nested proof","width":32,"height":32,
        "fps":{"numerator":30000,"denominator":1001},"duration_frames":8,"background":[0,0,0,0],"fonts":[],
        "layers":[{"id":"instance","color":[1,1,1,1],"transform":{"x":2,"y":2},
            "content":{"type":"composition","composition":"card"}}],
        "compositions":[{"id":"card","width":24,"height":24,"duration_frames":4,"background":[0,0,0,0],
            "layers":[{"id":"nested","color":[1,1,1,1],"content":{"type":"composition","composition":"mark"}}]},
            {"id":"mark","width":16,"height":16,"duration_frames":4,"background":[0,0,0,0],"layers":[
                {"id":"instance","color":[1,0.2,0.1,1],"content":{"type":"rect","width":6,"height":6},
                    "animations":[{"property":"x","keyframes":[{"frame":0,"value":0},{"frame":2,"value":8}]}]}]}]})
}

#[test]
fn public_v5_nested_validate_inspect_preview_cache_and_legacy_migration() {
    let root = root();
    let source = root.join("scene.json");
    let png = root.join("nested.png");
    let source_arg = source.to_str().unwrap();
    let png_arg = png.to_str().unwrap();
    let mut value = document();
    fs::write(&source, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
    assert_eq!(rve(&["validate", source_arg])["schema_version"], 5);
    let inspected = rve(&["inspect", source_arg]);
    assert_eq!(inspected["composition_definitions"], 2);
    assert_eq!(inspected["declared_visual_layers"], 3);
    let first = rve(&["preview", source_arg, "--frame", "0", "--output", png_arg]);
    let initial_bytes = fs::read(&png).unwrap();
    assert_eq!(&initial_bytes[..8], b"\x89PNG\r\n\x1a\n");
    let animated = rve(&["preview", source_arg, "--frame", "1", "--output", png_arg]);
    assert_ne!(first["cache_key"], animated["cache_key"]);
    assert_ne!(initial_bytes, fs::read(&png).unwrap());
    assert_eq!(
        rve(&["preview", source_arg, "--frame", "1", "--output", png_arg])["cache_hit"],
        true
    );
    // A nested definition edit must invalidate a root preview at the same requested frame.
    value["compositions"][1]["layers"][0]["color"] = json!([0.1, 0.8, 0.4, 1]);
    fs::write(&source, serde_json::to_vec(&value).unwrap()).unwrap();
    let edited = rve(&["preview", source_arg, "--frame", "1", "--output", png_arg]);
    assert_eq!(edited["cache_hit"], false);
    assert_ne!(edited["cache_key"], animated["cache_key"]);
    // A child beyond its own duration is transparent; root duration does not hold its last frame.
    let transparent = rve(&["preview", source_arg, "--frame", "4", "--output", png_arg]);
    let transparent_bytes = fs::read(&png).unwrap();
    assert_ne!(edited["cache_key"], transparent["cache_key"]);
    rve(&["preview", source_arg, "--frame", "7", "--output", png_arg]);
    assert_eq!(transparent_bytes, fs::read(&png).unwrap());
    let preserved = fs::read(&source).unwrap();
    let downgrade = root.join("v4-denied.json");
    assert!(
        fails(&[
            "migrate",
            source_arg,
            "--target-version",
            "4",
            "--output",
            downgrade.to_str().unwrap()
        ])["error"]
            .is_object()
    );
    assert!(!downgrade.exists());
    assert_eq!(fs::read(&source).unwrap(), preserved);
    value["schema_version"] = json!(4);
    fs::write(&source, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(fails(&["validate", source_arg])["error"].is_object());
    value["compositions"] = json!([]);
    assert!(serde_json::from_value::<rve_scene::Scene>(value.clone()).is_err());
    fs::write(&source, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(fails(&["validate", source_arg])["error"].is_object());
    // A genuine legacy document migrates non-destructively through the actual executable.
    value.as_object_mut().unwrap().remove("compositions");
    value["layers"] =
        json!([{"id":"legacy","color":[1,1,1,1],"content":{"type":"circle","radius":3}}]);
    let legacy = serde_json::to_vec(&value).unwrap();
    fs::write(&source, &legacy).unwrap();
    assert_eq!(rve(&["validate", source_arg])["schema_version"], 4);
    let migrated = root.join("v5.json");
    assert_eq!(
        rve(&[
            "migrate",
            source_arg,
            "--target-version",
            "5",
            "--output",
            migrated.to_str().unwrap()
        ])["schema_version"],
        5
    );
    assert_eq!(fs::read(&source).unwrap(), legacy);
    assert_eq!(
        rve(&["validate", migrated.to_str().unwrap()])["valid"],
        true
    );
    assert!(
        rve(&["schema", "--version", "5"])["properties"]
            .get("compositions")
            .is_some()
    );
    assert!(
        rve(&["schema", "--version", "4"])["properties"]
            .get("compositions")
            .is_none()
    );
    fs::remove_dir_all(root).unwrap();
}
