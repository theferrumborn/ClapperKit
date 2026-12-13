use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

fn rve() -> Command {
    Command::new(env!("CARGO_BIN_EXE_rve"))
}

fn root(tag: &str) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.target/tmp")
        .join(format!("miracle-cli-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn scene() -> Value {
    serde_json::json!({
        "schema_version": 24,
        "name": "miracle cli",
        "width": 320,
        "height": 180,
        "fps": {"numerator": 30, "denominator": 1},
        "duration_frames": 30,
        "background": [0.02, 0.03, 0.05, 1.0],
        "fonts": [],
        "layers": [
            {"id":"backdrop","content":{"type":"rect","width":320.0,"height":180.0,"radius":0.0},"color":[0.05,0.1,0.2,1.0],"transform":{"x":0.0,"y":0.0,"scale_x":1.0,"scale_y":1.0,"rotation_degrees":0.0,"opacity":1.0},"start_frame":0,"end_frame":30},
            {"id":"box","content":{"type":"rect","width":80.0,"height":80.0,"radius":8.0},"color":[1.0,0.55,0.18,1.0],"transform":{"x":120.0,"y":50.0,"scale_x":1.0,"scale_y":1.0,"rotation_degrees":0.0,"opacity":1.0},"start_frame":0,"end_frame":30}
        ]
    })
}

fn write_scene(root: &Path) -> PathBuf {
    let path = root.join("scene.json");
    std::fs::write(&path, serde_json::to_vec_pretty(&scene()).unwrap()).unwrap();
    path
}

fn parse_stdout(output: &std::process::Output) -> Value {
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn miracle_inspect_decompose_pick_and_edit() {
    let root = root("all");
    let scene = write_scene(&root);

    let inspect = parse_stdout(
        &rve()
            .args(["miracle", "inspect"])
            .arg(&scene)
            .args(["--frame", "0"])
            .output()
            .unwrap(),
    );
    assert_eq!(inspect["manifest"]["layers"].as_array().unwrap().len(), 2);
    assert_eq!(inspect["occurrence_count"], 2);

    let bundle = root.join("bundle");
    let decomposed = parse_stdout(
        &rve()
            .args(["miracle", "decompose"])
            .arg(&scene)
            .args(["--frame", "0", "--max-layers", "16", "--output"])
            .arg(&bundle)
            .output()
            .unwrap(),
    );
    assert_eq!(decomposed["layer_count"], 2);
    assert_eq!(decomposed["captured_layers"], 2);
    assert!(bundle.join("manifest.json").is_file());
    assert!(bundle.join("composite.png").is_file());
    assert!(bundle.join("depth.png").is_file());

    // No silent overwrite of an existing bundle.
    let refused = rve()
        .args(["miracle", "decompose"])
        .arg(&scene)
        .args(["--frame", "0", "--max-layers", "16", "--output"])
        .arg(&bundle)
        .output()
        .unwrap();
    assert!(!refused.status.success());

    let pick = parse_stdout(
        &rve()
            .args(["miracle", "pick"])
            .arg(&scene)
            .args(["--frame", "0", "--x", "160", "--y", "90"])
            .output()
            .unwrap(),
    );
    assert_eq!(pick["layer"]["id"], "box");
    assert_eq!(pick["layer"]["path"], "root/layers/1");

    let plan = root.join("plan.json");
    std::fs::write(
        &plan,
        serde_json::to_vec_pretty(&serde_json::json!({
            "schema_version": 1,
            "edits": [
                {"op":"set_opacity","layer":{"scope":null,"index":1},"value":0.5},
                {"op":"offset","layer":{"scope":null,"index":1},"x":20.0,"y":10.0}
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    let output = root.join("scene-edited.json");
    let edited = parse_stdout(
        &rve()
            .args(["miracle", "edit"])
            .arg(&scene)
            .args(["--plan"])
            .arg(&plan)
            .args(["--output"])
            .arg(&output)
            .output()
            .unwrap(),
    );
    assert_eq!(edited["operations"], 2);
    assert_eq!(edited["changed"], true);
    let written: Value = serde_json::from_slice(&std::fs::read(&output).unwrap()).unwrap();
    assert_eq!(written["layers"][1]["transform"]["opacity"], 0.5);
    assert_eq!(written["layers"][1]["transform"]["x"], 20.0);

    let _ = std::fs::remove_dir_all(root);
}
