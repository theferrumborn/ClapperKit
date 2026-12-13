use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

static ID: AtomicU64 = AtomicU64::new(0);
const FONT: &[u8] = include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf");

struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Self {
        // Keep CLI integration data on the configured KIOXIA workspace volume.
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "font-clean-scene22-{}-{}",
                std::process::id(),
                ID.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn invoke(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap()
}

fn success(args: &[&str]) -> Value {
    let output = invoke(args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn scene22_cli_prunes_unused_font_and_reopens_skinned_native_project() {
    let root = Sandbox::new();
    for name in ["fallback.ttf", "unused.ttf"] {
        fs::write(root.0.join(name), FONT).unwrap();
    }
    // Retain the full native-orbit document and add the valid Scene22 skin fixture.
    let mut document: Value = serde_json::from_slice(include_bytes!(
        "../../../examples/native3d-orbit/scene.json"
    ))
    .unwrap();
    document["schema_version"] = json!(22);
    document["fonts"] = json!([
        {"id":"fallback","path":"fallback.ttf","family":"Noto Sans"},
        {"id":"unused","path":"unused.ttf","family":"Noto Sans"}
    ]);
    document["font_scope"] = json!(["fallback"]);
    document["layers"][0]["content"]["scene"]["meshes"][0]["source"] = json!({
        "type":"skinned_indexed",
        "vertices":[
            {"position":[0,0,0],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[1,0,0],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[0,1,0],"normal":[0,0,1],"color":[1,1,1,1]}
        ],
        "triangles":[[0,1,2]],
        "skin":{
            "joints":[{
                "parent":null,
                "transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
                "animations":{"translation":[],"scale":[],"rotation":[]},
                "inverse_bind":[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]
            }],
            "influences":[
                {"joints":[0,65535,65535,65535],"weights":[1,0,0,0]},
                {"joints":[0,65535,65535,65535],"weights":[1,0,0,0]},
                {"joints":[0,65535,65535,65535],"weights":[1,0,0,0]}
            ]
        }
    });
    document["layers"].as_array_mut().unwrap().push(json!({
        "id":"fallback-proof",
        "content":{"type":"text","text":"Fallback","font":"fallback","size":12,"max_width":160},
        "color":[1,1,1,1]
    }));
    // Compare typed content because canonical output may spell out default fields.
    let expected_layers = rve_scene::parse_scene_bytes(&serde_json::to_vec(&document).unwrap())
        .unwrap()
        .layers;
    let scene = root.0.join("scene.json");
    fs::write(&scene, serde_json::to_vec_pretty(&document).unwrap()).unwrap();
    let scene_arg = scene.to_str().unwrap();
    let hash = success(&["inspect", scene_arg])["content_hash"]
        .as_str()
        .unwrap()
        .to_owned();

    let result = success(&["fonts", "prune-unused", scene_arg, "--expected-hash", &hash]);
    assert_eq!(result["changed"], true);
    assert_eq!(result["removed_ids"], json!(["unused"]));
    assert!(root.0.join("unused.ttf").is_file());

    // Reopening through Project proves both serialized Scene22 validity and local asset resolution.
    let reopened = rve_project::Project::open(&scene).unwrap();
    assert_eq!(reopened.scene.schema_version, 22);
    assert_eq!(reopened.scene.fonts.len(), 1);
    assert_eq!(reopened.scene.fonts[0].id, "fallback");
    assert_eq!(reopened.scene.layers, expected_layers);
    let source = &reopened.scene.layers[0];
    let encoded_source = serde_json::to_value(source).unwrap();
    assert_eq!(
        encoded_source["content"]["scene"]["meshes"][0]["source"]["type"],
        "skinned_indexed"
    );
    assert!(encoded_source["content"]["scene"]["meshes"][0]["source"]["skin"].is_object());
    assert_eq!(
        serde_json::to_value(&reopened.scene.layers[1]).unwrap()["content"]["font"],
        "fallback"
    );

    let bytes = fs::read(&scene).unwrap();
    let current_hash = result["content_hash"].as_str().unwrap();
    let noop = success(&[
        "fonts",
        "prune-unused",
        scene_arg,
        "--expected-hash",
        current_hash,
    ]);
    assert_eq!(noop["changed"], false);
    assert_eq!(noop["removed_ids"], json!([]));
    assert_eq!(fs::read(&scene).unwrap(), bytes);
}
