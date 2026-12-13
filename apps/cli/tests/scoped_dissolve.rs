//! Real CLI editing keeps source files and refuses invalid dissolve publication.
use serde_json::json;
use std::{fs, path::Path, process::Command};

#[test]
fn cli_creates_dissolve_and_rejects_reversed_order_without_output() {
    // All fixture and result files remain on the workspace volume.
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!("dissolve-cli-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let scene = dir.join("scene.json");
    let ops = dir.join("ops.json");
    let output = dir.join("edited.json");
    let invalid = dir.join("invalid.json");
    let original = serde_json::to_vec(&json!({"schema_version":5,"name":"dissolve-cli",
        "width":8,"height":8,"fps":{"numerator":30,"denominator":1},"duration_frames":8,
        "background":[0,0,0,1],"fonts":[],"layers":[
          {"id":"old","content":{"type":"composition","composition":"a"},"color":[1,1,1,1]},
          {"id":"new","content":{"type":"composition","composition":"b"},"color":[1,1,1,1]}],
        "compositions":[
          {"id":"a","width":8,"height":8,"duration_frames":8,"background":[1,0,0,1],"layers":[]},
          {"id":"b","width":8,"height":8,"duration_frames":8,"background":[0,0,1,1],"layers":[]}]}))
    .unwrap();
    fs::write(&scene, &original).unwrap();
    let run = |path: &Path| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("edit")
            .arg(&scene)
            .arg("--ops")
            .arg(&ops)
            .arg("--output")
            .arg(path)
            .output()
            .unwrap()
    };
    fs::write(
        &ops,
        serde_json::to_vec(
            &json!({"version":1,"operations":[{"type":"add_scoped_dissolve",
        "outgoing":"old","incoming":"new","start_frame":1,"end_frame":5}]}),
        )
        .unwrap(),
    )
    .unwrap();
    let result = run(&output);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let edited = rve_scene::parse_scene_bytes(&fs::read(&output).unwrap()).unwrap();
    assert_eq!(edited.layers[1].animations.len(), 1);
    assert_eq!(fs::read(&scene).unwrap(), original);
    fs::write(
        &ops,
        serde_json::to_vec(
            &json!({"version":1,"operations":[{"type":"add_scoped_dissolve",
        "outgoing":"new","incoming":"old","start_frame":1,"end_frame":5}]}),
        )
        .unwrap(),
    )
    .unwrap();
    assert!(!run(&invalid).status.success());
    assert!(!invalid.exists());
    assert_eq!(fs::read(&scene).unwrap(), original);
    fs::remove_dir_all(dir).unwrap();
}
