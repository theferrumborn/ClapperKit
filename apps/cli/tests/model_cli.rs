use serde_json::Value;
use std::path::PathBuf;
use std::process::Command;

fn rve() -> Command {
    Command::new(env!("CARGO_BIN_EXE_rve"))
}

fn root(tag: &str) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.target/tmp")
        .join(format!("model-cli-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

#[test]
fn model_inspect_reports_gltf_metadata_and_bounds() {
    let root = root("inspect");
    let model = root.join("triangle.gltf");
    std::fs::write(
        &model,
        br#"{
          "asset": {"version": "2.0"},
          "nodes": [{"mesh": 0, "name": "triangle"}],
          "meshes": [{"name": "triangle", "primitives": [{
            "attributes": {"POSITION": 0}, "indices": 1, "mode": 4
          }]}],
          "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
             "min": [-1, 0, 0], "max": [1, 1, 0]},
            {"bufferView": 1, "componentType": 5123, "count": 3, "type": "SCALAR"}
          ],
          "bufferViews": [
            {"buffer": 0, "byteLength": 36},
            {"buffer": 0, "byteOffset": 36, "byteLength": 6}
          ],
          "buffers": [{"byteLength": 42}]
        }"#,
    )
    .unwrap();
    let output = rve()
        .args(["model", "inspect"])
        .arg(&model)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    let report = &value["report"];
    assert_eq!(report["container"], "gltf");
    assert_eq!(report["nodes"], 1);
    assert_eq!(report["meshes"], 1);
    assert_eq!(report["primitives"], 1);
    assert_eq!(report["vertex_references"], 3);
    assert_eq!(report["triangles"], 1);
    assert_eq!(report["mesh_local_bounds"]["min"][0], -1.0);
    assert_eq!(report["mesh_local_bounds"]["max"][1], 1.0);
    assert_eq!(report["blake3"].as_str().unwrap().len(), 64);
    assert!(report["unsupported"].as_array().unwrap().is_empty());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn model_inspect_rejects_missing_and_invalid_files() {
    let root = root("reject");
    let missing = rve()
        .args(["model", "inspect"])
        .arg(root.join("missing.glb"))
        .output()
        .unwrap();
    assert!(!missing.status.success());

    let invalid = root.join("invalid.gltf");
    std::fs::write(&invalid, b"not a gltf").unwrap();
    let output = rve()
        .args(["model", "inspect"])
        .arg(&invalid)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("invalid glTF"));

    let _ = std::fs::remove_dir_all(root);
}
