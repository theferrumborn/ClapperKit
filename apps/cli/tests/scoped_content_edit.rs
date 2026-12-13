//! Exercise owner-scoped content replacement through the actual CLI.

use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn edit(scene: &Path, ops: &Path, output: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("edit")
        .arg(scene)
        .arg("--ops")
        .arg(ops)
        .arg("--output")
        .arg(output)
        .output()
        .unwrap()
}

#[test]
fn scoped_content_edits_nested_shared_definition_and_fails_atomically() {
    // The configured temporary directory stays on the workspace volume.
    let root = std::env::temp_dir().join(format!("rve-scoped-content-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let scene = root.join("scene.json");
    let ops = root.join("ops.json");
    let output = root.join("edited.json");
    let rejected = root.join("rejected.json");
    let source = json!({
        "schema_version":5,"name":"scoped-content-cli","width":64,"height":64,
        "fps":{"numerator":30,"denominator":1},"duration_frames":10,
        "background":[0,0,0,1],"fonts":[],
        "layers":[
            {"id":"shared","content":{"type":"rect","width":8,"height":8},"color":[1,1,1,1]},
            {"id":"first","content":{"type":"composition","composition":"chapter"},"color":[1,1,1,1]},
            {"id":"outer","content":{"type":"composition","composition":"wrapper"},"color":[1,1,1,1]}
        ],
        "compositions":[
            {"id":"chapter","width":64,"height":64,"duration_frames":10,"background":[0,0,0,0],"layers":[
                {"id":"shared","content":{"type":"rect","width":8,"height":8},"color":[1,0,0,1],"mask":{"content":{"type":"circle","radius":2}}}
            ]},
            {"id":"wrapper","width":64,"height":64,"duration_frames":10,"background":[0,0,0,0],"layers":[
                {"id":"nested","content":{"type":"composition","composition":"chapter"},"color":[1,1,1,1]}
            ]}
        ]
    });
    let original = serde_json::to_vec(&source).unwrap();
    fs::write(&scene, &original).unwrap();
    fs::write(&ops, serde_json::to_vec(&json!({"version":1,"operations":[
        {"type":"replace_scoped_layer_content","composition":"chapter","id":"shared","content":{"type":"circle","radius":5}},
        {"type":"replace_scoped_layer_content","composition":"chapter","id":"shared","mask":true,"content":{"type":"rect","width":3,"height":4}}
    ]})).unwrap()).unwrap();
    let result = edit(&scene, &ops, &output);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(fs::read(&scene).unwrap(), original);
    let result: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
    assert_eq!(result["layers"][0]["content"]["type"], "rect");
    assert_eq!(
        result["compositions"][0]["layers"][0]["content"]["type"],
        "circle"
    );
    assert_eq!(
        result["compositions"][0]["layers"][0]["mask"]["content"]["type"],
        "rect"
    );
    assert_eq!(
        result["compositions"][1]["layers"][0]["content"]["composition"],
        "chapter"
    );

    // A later dangling asset must reject the whole transaction without an output.
    fs::write(&ops, serde_json::to_vec(&json!({"version":1,"operations":[
        {"type":"replace_scoped_layer_content","id":"shared","content":{"type":"circle","radius":1}},
        {"type":"replace_scoped_layer_content","composition":"chapter","id":"shared","content":{"type":"image","asset":"missing","width":4,"height":4}}
    ]})).unwrap()).unwrap();
    assert!(!edit(&scene, &ops, &rejected).status.success());
    assert!(!rejected.exists());
    assert_eq!(fs::read(&scene).unwrap(), original);
    fs::remove_dir_all(root).unwrap();
}
