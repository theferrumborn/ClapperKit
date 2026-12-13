//! Publish ordered local clocks through the actual CLI without replacing files.
use serde_json::{Value, json};
use std::{fs, path::PathBuf, process::Command};

#[test]
fn stagger_command_publishes_ordered_clocks_and_rejects_collisions() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!("layer-stagger-cli-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let layer = |id: &str, y| {
        json!({"id":id,"content":{"type":"rect","width":4,"height":4},
        "transform":{"y":y},"color":[1,0,0,1],"animations":[{"property":"x",
        "keyframes":[{"frame":0,"value":0},{"frame":4,"value":8}]}]})
    };
    let scene = json!({"schema_version":5,"name":"stagger","width":32,"height":16,
        "fps":{"numerator":30,"denominator":1},"duration_frames":20,
        "background":[0,0,0,0],"fonts":[],"layers":[layer("a",0),layer("b",8)]});
    let script = json!({"version":1,"composition":null,"layers":["a","b"],
        "mapping":{"start_frame":2,"delay_frames":1,"stagger_frames":3,
        "duration_frames":5,"iterations":2,"direction":"alternate"}});
    fs::write(root.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
    fs::write(
        root.join("script.json"),
        serde_json::to_vec(&script).unwrap(),
    )
    .unwrap();
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("apply-layer-stagger")
            .arg(root.join("scene.json"))
            .arg("--script")
            .arg(root.join("script.json"))
            .arg("--output")
            .arg(root.join("out.json"))
            .output()
            .unwrap()
    };
    let output = run();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let receipt: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(receipt["placements"][0]["onset_frame"], 3);
    assert_eq!(receipt["placements"][1]["onset_frame"], 6);
    let before = fs::read(root.join("out.json")).unwrap();
    // Repeating publication never replaces the already accepted scene.
    assert!(!run().status.success());
    assert_eq!(fs::read(root.join("out.json")).unwrap(), before);
    fs::remove_dir_all(root).unwrap();
}
