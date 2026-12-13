//! Exercise the public migration and schema commands without producing video.
use serde_json::{Value, json};
use std::{
    fs,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn cli_migrates_scene24_and_publishes_scene25_schema() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!("scene25-migration-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let source = root.join("scene24.json");
    let output = root.join("scene25.json");
    let original = json!({"schema_version":24,"name":"migration","width":64,"height":64,
        "fps":{"numerator":30,"denominator":1},"duration_frames":30,
        "background":[0,0,0,1],"fonts":[],"layers":[]});
    let bytes = serde_json::to_vec(&original).unwrap();
    fs::write(&source, &bytes).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "migrate",
            source.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--target-version",
            "25",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    // Migration creates a separate file and leaves all existing scene values intact.
    assert_eq!(fs::read(&source).unwrap(), bytes);
    let mut migrated: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
    assert_eq!(migrated["schema_version"], 25);
    migrated["schema_version"] = json!(24);
    let previous = rve_scene::parse_scene_bytes(&bytes).unwrap();
    assert_eq!(migrated, serde_json::to_value(previous).unwrap());
    let schema = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["schema", "--version", "25"])
        .output()
        .unwrap();
    assert!(
        schema.status.success(),
        "{}",
        String::from_utf8_lossy(&schema.stderr)
    );
    let value: Value = serde_json::from_slice(&schema.stdout).unwrap();
    assert_eq!(value["properties"]["schema_version"]["const"], 25);
    let next = root.join("scene26.json");
    let prior_bytes = fs::read(&output).unwrap();
    let migrated = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "migrate",
            output.to_str().unwrap(),
            "--output",
            next.to_str().unwrap(),
            "--target-version",
            "26",
        ])
        .output()
        .unwrap();
    assert!(
        migrated.status.success(),
        "{}",
        String::from_utf8_lossy(&migrated.stderr)
    );
    let next_bytes = fs::read(&next).unwrap();
    let scene: Value = serde_json::from_slice(&next_bytes).unwrap();
    assert_eq!(scene["schema_version"], 26);
    // Both previously written files remain byte-identical after the second migration.
    assert_eq!(fs::read(&source).unwrap(), bytes);
    assert_eq!(fs::read(&output).unwrap(), prior_bytes);
    let final_path = root.join("scene27.json");
    let final_migration = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "migrate",
            next.to_str().unwrap(),
            "--output",
            final_path.to_str().unwrap(),
            "--target-version",
            "27",
        ])
        .output()
        .unwrap();
    assert!(
        final_migration.status.success(),
        "{}",
        String::from_utf8_lossy(&final_migration.stderr)
    );
    let final_scene: Value = serde_json::from_slice(&fs::read(final_path).unwrap()).unwrap();
    assert_eq!(final_scene["schema_version"], 27);
    assert_eq!(fs::read(next).unwrap(), next_bytes);
}
