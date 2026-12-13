//! Exercise composition-local transform and color edits through the actual CLI.

use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn cli(args: &[&Path]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("edit")
        .arg(args[0])
        .arg("--ops")
        .arg(args[1])
        .arg("--output")
        .arg(args[2])
        .output()
        .unwrap()
}

#[test]
fn scoped_edits_preserve_shared_instances_and_reject_invalid_color() {
    // Use the configured temporary directory so artifacts remain on the workspace volume.
    let root = std::env::temp_dir().join(format!("rve-scoped-layer-cli-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let scene = root.join("scene.json");
    let ops = root.join("ops.json");
    let output = root.join("edited.json");
    let rejected = root.join("rejected.json");
    let source = json!({
        "schema_version":5,"name":"scoped-edit-cli","width":64,"height":64,
        "fps":{"numerator":30,"denominator":1},"duration_frames":10,
        "background":[0,0,0,1],"fonts":[],
        "layers":[
            {"id":"shared","content":{"type":"rect","width":8,"height":8},"color":[1,1,1,1]},
            {"id":"a","content":{"type":"composition","composition":"chapter"},"color":[1,1,1,1]},
            {"id":"b","content":{"type":"composition","composition":"chapter"},"color":[1,1,1,1]}
        ],
        "compositions":[{"id":"chapter","width":64,"height":64,"duration_frames":10,
            "background":[0,0,0,0],"layers":[
                {"id":"shared","content":{"type":"rect","width":8,"height":8},"color":[1,0,0,1]}
            ]}]
    });
    let original = serde_json::to_vec(&source).unwrap();
    fs::write(&scene, &original).unwrap();
    fs::write(&ops, serde_json::to_vec(&json!({"version":1,"operations":[
        {"type":"set_scoped_layer_transform","id":"shared","composition":"chapter","transform":{"x":12,"y":-3}},
        {"type":"set_scoped_layer_color","id":"shared","composition":"chapter","color":[0.1,0.2,0.3,1]},
        {"type":"set_scoped_layer_gradient","id":"shared","composition":"chapter","gradient":{"type":"linear","start":[0,0],"end":[8,0],"stops":[{"offset":0,"color":[1,0,0,1]},{"offset":1,"color":[0,0,1,1]}]}},
        {"type":"set_scoped_layer_window","id":"shared","composition":"chapter","start_frame":2,"end_frame":7},
        {"type":"set_scoped_layer_effects","id":"shared","composition":"chapter","effects":[{"type":"blur","sigma":1.0},{"type":"glow","sigma":1.0,"color":[0,0,0,1],"intensity":1.0}]},
        {"type":"add_scoped_layer","composition":"chapter","index":0,"layer":{"id":"added","content":{"type":"rect","width":4,"height":4},"color":[0,1,0,1]}},
        {"type":"move_scoped_layer","composition":"chapter","id":"added","index":1}
    ]})).unwrap()).unwrap();
    let result = cli(&[&scene, &ops, &output]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let edit: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(edit["changed"], true);
    assert_eq!(edit["operations"], 7);
    assert_eq!(fs::read(&scene).unwrap(), original);
    let edited: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
    assert_eq!(edited["layers"][0]["color"], json!([1.0, 1.0, 1.0, 1.0]));
    assert_eq!(
        edited["compositions"][0]["layers"][0]["transform"]["x"],
        json!(12.0)
    );
    assert_eq!(
        edited["compositions"][0]["layers"][0]["color"],
        json!([0.1, 0.2, 0.3, 1.0])
    );
    assert_eq!(edited["layers"][1]["content"]["composition"], "chapter");
    assert_eq!(edited["layers"][2]["content"]["composition"], "chapter");
    // A scoped gradient edit must affect the shared definition, not the root layer.
    assert_eq!(
        edited["compositions"][0]["layers"][0]["gradient"]["type"],
        "linear"
    );
    assert!(edited["layers"][0].get("gradient").is_none());
    assert_eq!(edited["compositions"][0]["layers"][0]["start_frame"], 2);
    assert_eq!(edited["compositions"][0]["layers"][0]["end_frame"], 7);
    // The ordered effect chain belongs only to the selected shared definition.
    assert_eq!(
        edited["compositions"][0]["layers"][0]["effects"][0]["type"],
        "blur"
    );
    assert_eq!(
        edited["compositions"][0]["layers"][0]["effects"][1]["type"],
        "glow"
    );
    assert!(edited["layers"][0].get("effects").is_none());
    assert_eq!(edited["compositions"][0]["layers"][1]["id"], "added");
    let inspected = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("inspect")
        .arg(&output)
        .output()
        .unwrap();
    assert!(inspected.status.success());
    let info: Value = serde_json::from_slice(&inspected.stdout).unwrap();
    assert_eq!(info["content_hash"], edit["content_hash"]);

    // A bad final color must not publish a sibling or alter the source.
    fs::write(&ops, serde_json::to_vec(&json!({"version":1,"operations":[
        {"type":"set_scoped_layer_color","id":"shared","composition":"chapter","color":[2,0,0,1]}
    ]})).unwrap()).unwrap();
    assert!(!cli(&[&scene, &ops, &rejected]).status.success());
    assert!(!rejected.exists());
    assert_eq!(fs::read(&scene).unwrap(), original);
    // A later missing layer must cancel a structurally valid insertion.
    fs::write(&ops, serde_json::to_vec(&json!({"version":1,"operations":[
        {"type":"add_scoped_layer","composition":"chapter","layer":{"id":"added","content":{"type":"rect","width":4,"height":4},"color":[0,1,0,1]}},
        {"type":"remove_scoped_layer","composition":"chapter","id":"missing"}
    ]})).unwrap()).unwrap();
    assert!(!cli(&[&scene, &ops, &rejected]).status.success());
    assert!(!rejected.exists());
    assert_eq!(fs::read(&scene).unwrap(), original);
    // An invalid later window must discard earlier valid edits and publish nothing.
    fs::write(&ops, serde_json::to_vec(&json!({"version":1,"operations":[
        {"type":"set_scoped_layer_color","id":"shared","color":[0.1,0.2,0.3,1]},
        {"type":"set_scoped_layer_window","id":"shared","composition":"chapter","start_frame":7,"end_frame":7}
    ]})).unwrap()).unwrap();
    assert!(!cli(&[&scene, &ops, &rejected]).status.success());
    assert!(!rejected.exists());
    assert_eq!(fs::read(&scene).unwrap(), original);
    // Whole-mask edit addresses the shared definition without changing the root.
    let masked = root.join("masked.json");
    fs::write(&ops, serde_json::to_vec(&json!({"version":1,"operations":[
        {"type":"set_scoped_layer_mask","id":"shared","composition":"chapter","mask":{"content":{"type":"circle","radius":3}}}
    ]})).unwrap()).unwrap();
    let mask_result = cli(&[&scene, &ops, &masked]);
    assert!(
        mask_result.status.success(),
        "{}",
        String::from_utf8_lossy(&mask_result.stderr)
    );
    let mask_scene: Value = serde_json::from_slice(&fs::read(&masked).unwrap()).unwrap();
    assert!(mask_scene["layers"][0].get("mask").is_none());
    assert_eq!(
        mask_scene["compositions"][0]["layers"][0]["mask"]["content"]["type"],
        "circle"
    );
    // Invalid mask references reject the complete request without publication.
    fs::write(&ops, serde_json::to_vec(&json!({"version":1,"operations":[
        {"type":"set_scoped_layer_color","id":"shared","color":[0.1,0.2,0.3,1]},
        {"type":"set_scoped_layer_mask","id":"shared","composition":"chapter","mask":{"content":{"type":"image","asset":"absent","width":4,"height":4}}}
    ]})).unwrap()).unwrap();
    assert!(!cli(&[&scene, &ops, &rejected]).status.success());
    assert!(!rejected.exists());
    assert_eq!(fs::read(&scene).unwrap(), original);
    fs::remove_dir_all(root).unwrap();
}
