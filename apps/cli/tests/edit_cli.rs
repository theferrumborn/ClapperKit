use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

#[test]
fn scoped_timeline_cli_set_remove_and_reject_atomically() {
    let root = TestRoot::new();
    let dir = root.path("timeline-project");
    assert_success(run(
        &root,
        &[
            "project",
            "new",
            dir.to_str().unwrap(),
            "--style",
            "flat-vector",
        ],
    ));
    let source = dir.join("scene.json");
    let mut scene: Value = serde_json::from_slice(&fs::read(&source).unwrap()).unwrap();
    // The short test clock requires an unanimated layer; the preset's long tracks exceed it.
    let orb = scene["layers"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|layer| layer["id"] == "orb")
        .unwrap();
    orb["animations"] = json!([]);
    let source_bytes = serde_json::to_vec(&scene).unwrap();
    fs::write(&source, &source_bytes).unwrap();
    let operations = root.path("timeline-ops.json");
    // An explicit local timeline can be authored without replacing the entire shot.
    let timeline = json!({"stages":[{"stagger_index":0,"mapping":{
        "start_frame":0,"delay_frames":0,"stagger_frames":0,
        "duration_frames":4,"iterations":2,"direction":"alternate"
    }}]});
    fs::write(
        &operations,
        serde_json::to_vec(&json!({"version":1,"operations":[
            {"type":"set_scoped_layer_timeline","id":"orb","timeline":timeline}
        ]}))
        .unwrap(),
    )
    .unwrap();
    let edited = dir.join("timeline-edited.json");
    assert_success(run(
        &root,
        &[
            "edit",
            source.to_str().unwrap(),
            "--ops",
            operations.to_str().unwrap(),
            "--output",
            edited.to_str().unwrap(),
        ],
    ));
    let doc: Value = serde_json::from_slice(&fs::read(&edited).unwrap()).unwrap();
    let orb = doc["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|layer| layer["id"] == "orb")
        .unwrap();
    assert_eq!(orb["timeline"], timeline);
    assert_eq!(fs::read(&source).unwrap(), source_bytes);
    fs::write(
        &operations,
        serde_json::to_vec(&json!({"version":1,"operations":[
            {"type":"remove_scoped_layer_timeline","id":"orb"}
        ]}))
        .unwrap(),
    )
    .unwrap();
    let restored = dir.join("timeline-restored.json");
    assert_success(run(
        &root,
        &[
            "edit",
            edited.to_str().unwrap(),
            "--ops",
            operations.to_str().unwrap(),
            "--output",
            restored.to_str().unwrap(),
        ],
    ));
    let restored_doc: Value = serde_json::from_slice(&fs::read(&restored).unwrap()).unwrap();
    let restored_orb = restored_doc["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|layer| layer["id"] == "orb")
        .unwrap();
    assert!(restored_orb.get("timeline").is_none());
    // A second removal fails and leaves both the input and proposed output untouched.
    let restored_bytes = fs::read(&restored).unwrap();
    let rejected = dir.join("timeline-rejected.json");
    assert!(
        !run(
            &root,
            &[
                "edit",
                restored.to_str().unwrap(),
                "--ops",
                operations.to_str().unwrap(),
                "--output",
                rejected.to_str().unwrap()
            ]
        )
        .status
        .success()
    );
    assert!(!rejected.exists());
    assert_eq!(fs::read(&restored).unwrap(), restored_bytes);
}

#[test]
fn scoped_mask_animation_tracks_work_through_cli_and_rollback() {
    let root = TestRoot::new();
    let dir = root.path("mask-track-project");
    assert_success(run(
        &root,
        &[
            "project",
            "new",
            dir.to_str().unwrap(),
            "--style",
            "flat-vector",
        ],
    ));
    let source = dir.join("scene.json");
    let mut scene: Value = serde_json::from_slice(&fs::read(&source).unwrap()).unwrap();
    let mut layer = scene["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|layer| layer["id"] == "orb")
        .unwrap()
        .clone();
    // The original layer animations remain independent of the newly authored mask animation.
    layer["mask"] = json!({"content":{"type":"circle","radius":12}});
    scene["compositions"] = json!([{"id":"shared","width":scene["width"],"height":scene["height"],"duration_frames":scene["duration_frames"],"background":[0,0,0,0],"layers":[layer]}]);
    let original = serde_json::to_vec(&scene).unwrap();
    fs::write(&source, &original).unwrap();
    let ops = root.path("mask-ops.json");
    let track =
        json!({"property":"x","keyframes":[{"frame":0,"value":0.0},{"frame":30,"value":20.0}]});
    fs::write(&ops, serde_json::to_vec(&json!({"version":1,"operations":[{"type":"add_scoped_mask_track","composition":"shared","id":"orb","track":track}]})).unwrap()).unwrap();
    let output = dir.join("mask-edited.json");
    assert_success(run(
        &root,
        &[
            "edit",
            source.to_str().unwrap(),
            "--ops",
            ops.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ],
    ));
    let edited: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
    assert_eq!(
        edited["compositions"][0]["layers"][0]["mask"]["animations"][0]["property"],
        "x"
    );
    assert_eq!(
        edited["compositions"][0]["layers"][0]["animations"],
        scene["compositions"][0]["layers"][0]["animations"]
    );
    assert_eq!(fs::read(&source).unwrap(), original);
    // A duplicate addition must not publish an output or change the input.
    let rejected = dir.join("duplicate.json");
    assert!(
        !run(
            &root,
            &[
                "edit",
                output.to_str().unwrap(),
                "--ops",
                ops.to_str().unwrap(),
                "--output",
                rejected.to_str().unwrap()
            ]
        )
        .status
        .success()
    );
    assert!(!rejected.exists());
}

struct TestRoot(PathBuf);

impl TestRoot {
    fn new() -> Self {
        // Keep every fixture on the project SSD, matching the cargo-ssd TMPDIR layout.
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "cli-edit-{}-{}",
                std::process::id(),
                NEXT_ROOT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(root.join("tmp")).unwrap();
        fs::create_dir_all(root.join("cache")).unwrap();
        Self(root)
    }

    fn path(&self, child: &str) -> PathBuf {
        self.0.join(child)
    }
}

impl Drop for TestRoot {
    fn drop(&mut self) {
        // Remove only this test's uniquely named fixture directory.
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(root: &TestRoot, args: &[&str]) -> Output {
    // Child processes inherit the project's SSD-local temporary and cache directories.
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .env("TMPDIR", root.path("tmp"))
        .env("XDG_CACHE_HOME", root.path("cache"))
        .output()
        .unwrap()
}

fn assert_success(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}
{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn edit_writes_verified_sibling_without_touching_source_or_clobbering() {
    let root = TestRoot::new();
    let project_dir = root.path("project");
    let project_dir_arg = project_dir.to_str().unwrap();
    assert_success(run(
        &root,
        &["project", "new", project_dir_arg, "--style", "flat-vector"],
    ));

    let source = project_dir.join("scene.json");
    let source_arg = source.to_str().unwrap();
    let original_bytes = fs::read(&source).unwrap();
    let original: Value = serde_json::from_slice(&original_bytes).unwrap();
    let source_schema = original["schema_version"].clone();
    let layer_id = original["layers"][0]["id"].as_str().unwrap();

    let ops = root.path("edit.json");
    fs::write(
        &ops,
        serde_json::to_vec(&json!({
            "version": 1,
            "operations": [{
                "type": "set_layer_color",
                "id": layer_id,
                "color": [0.13, 0.37, 0.79, 1.0]
            }]
        }))
        .unwrap(),
    )
    .unwrap();
    let ops_arg = ops.to_str().unwrap();
    let output_scene = project_dir.join("scene-edited.json");
    let output_arg = output_scene.to_str().unwrap();

    let response = assert_success(run(
        &root,
        &["edit", source_arg, "--ops", ops_arg, "--output", output_arg],
    ));
    assert_eq!(response["changed"], true);
    assert_eq!(response["schema_version"], source_schema);
    assert_eq!(response["operations"], 1);
    assert_eq!(fs::read(&source).unwrap(), original_bytes);

    let edited: Value = serde_json::from_slice(&fs::read(&output_scene).unwrap()).unwrap();
    assert_eq!(edited["schema_version"], source_schema);
    assert_eq!(edited["layers"][0]["color"], json!([0.13, 0.37, 0.79, 1.0]));
    assert_success(run(&root, &["validate", output_arg]));

    // An f32 midpoint counterexample must retain Scene20+ decimal semantics.
    let exact_ops = root.path("exact-edit.json");
    fs::write(&exact_ops, format!(r#"{{"version":1,"operations":[{{"type":"set_layer_color","id":"{layer_id}","color":[0.500000029802322387695312500000000001,0,0,1]}}]}}"#)).unwrap();
    let exact_output = project_dir.join("exact-edited.json");
    assert_success(run(
        &root,
        &[
            "edit",
            source_arg,
            "--ops",
            exact_ops.to_str().unwrap(),
            "--output",
            exact_output.to_str().unwrap(),
        ],
    ));
    let exact_scene = rve_scene::parse_scene_bytes(&fs::read(exact_output).unwrap()).unwrap();
    assert_eq!(exact_scene.layers[0].color[0].to_bits(), 0x3f000001);

    // The default publication mode must preserve an existing output byte for byte.
    let sentinel = b"keep this pre-existing output";
    fs::write(&output_scene, sentinel).unwrap();
    let collision = run(
        &root,
        &["edit", source_arg, "--ops", ops_arg, "--output", output_arg],
    );
    assert!(!collision.status.success());
    assert_eq!(fs::read(&output_scene).unwrap(), sentinel);
    assert_eq!(fs::read(&source).unwrap(), original_bytes);

    #[cfg(unix)]
    {
        // Publish through the checked canonical parent, even when input used a symlink alias.
        let alias = root.path("project-alias");
        std::os::unix::fs::symlink(&project_dir, &alias).unwrap();
        let alias_output = alias.join("alias-edited.json");
        let response = assert_success(run(
            &root,
            &[
                "edit",
                source_arg,
                "--ops",
                ops_arg,
                "--output",
                alias_output.to_str().unwrap(),
            ],
        ));
        assert_eq!(
            response["output"].as_str().unwrap(),
            project_dir
                .canonicalize()
                .unwrap()
                .join("alias-edited.json")
                .to_str()
                .unwrap()
        );
    }

    // Unknown request fields and a late operation failure must publish no partial scene.
    for (name, request) in [
        (
            "unknown-field",
            json!({
                "version": 1,
                "operations": [{"type": "remove_layer", "id": layer_id, "unexpected": true}]
            }),
        ),
        (
            "rollback",
            json!({
                "version": 1,
                "operations": [
                    {"type": "set_layer_color", "id": layer_id, "color": [0.8, 0.2, 0.1, 1.0]},
                    {"type": "remove_layer", "id": "missing-layer"}
                ]
            }),
        ),
    ] {
        let invalid_ops = root.path(&format!("{name}.json"));
        let invalid_output = project_dir.join(format!("{name}-output.json"));
        fs::write(&invalid_ops, serde_json::to_vec(&request).unwrap()).unwrap();
        let invalid_ops_arg = invalid_ops.to_str().unwrap();
        let invalid_output_arg = invalid_output.to_str().unwrap();
        let rejected = run(
            &root,
            &[
                "edit",
                source_arg,
                "--ops",
                invalid_ops_arg,
                "--output",
                invalid_output_arg,
            ],
        );
        assert!(
            !rejected.status.success(),
            "request unexpectedly accepted: {name}"
        );
        assert!(
            !invalid_output.exists(),
            "failed edit published output: {name}"
        );
        assert_eq!(fs::read(&source).unwrap(), original_bytes);
    }

    // Output must remain beside the source scene so relative project assets stay valid.
    let outside_dir = root.path("outside");
    fs::create_dir_all(&outside_dir).unwrap();
    let outside_output = outside_dir.join("edited.json");
    let outside_arg = outside_output.to_str().unwrap();
    let outside = run(
        &root,
        &[
            "edit",
            source_arg,
            "--ops",
            ops_arg,
            "--output",
            outside_arg,
        ],
    );
    assert!(!outside.status.success());
    assert!(!outside_output.exists());
    assert_eq!(fs::read(&source).unwrap(), original_bytes);
}

#[test]
fn scoped_text_edits_use_owner_and_mask_without_partial_publication() {
    let root = TestRoot::new();
    let dir = root.path("project-scoped-text");
    assert_success(run(
        &root,
        &[
            "project",
            "new",
            dir.to_str().unwrap(),
            "--style",
            "flat-vector",
        ],
    ));
    let source = dir.join("scene.json");
    let mut scene: Value = serde_json::from_slice(&fs::read(&source).unwrap()).unwrap();
    let text_index = scene["layers"]
        .as_array()
        .unwrap()
        .iter()
        .position(|layer| layer["id"] == "title")
        .unwrap();
    let original_layer = scene["layers"][text_index].clone();
    let mut child_layer = original_layer.clone();
    child_layer["mask"] = json!({"content":original_layer["content"]});
    scene["layers"][text_index]["mask"] = json!({"content":original_layer["content"]});
    scene["compositions"] = json!([
        {"id":"target","width":scene["width"],"height":scene["height"],
         "duration_frames":scene["duration_frames"],"background":[0,0,0,0],"layers":[child_layer]},
        {"id":"control","width":scene["width"],"height":scene["height"],
         "duration_frames":scene["duration_frames"],"background":[0,0,0,0],"layers":[original_layer]}
    ]);
    let original = serde_json::to_vec(&scene).unwrap();
    fs::write(&source, &original).unwrap();
    let ops = root.path("scoped-text-ops.json");
    fs::write(&ops, serde_json::to_vec(&json!({"version":1,"operations":[
        {"type":"set_scoped_text","id":"title","mask":true,"text":"Kök maske"},
        {"type":"set_scoped_text","id":"title","composition":"target","text":"İçerik — yeni"},
        {"type":"set_scoped_text","id":"title","composition":"target","mask":true,"text":"İç maske"}
    ]})).unwrap()).unwrap();
    let output = dir.join("scoped-edited.json");
    assert_success(run(
        &root,
        &[
            "edit",
            source.to_str().unwrap(),
            "--ops",
            ops.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ],
    ));
    let edited: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
    // Identical IDs do not allow a requested scope to modify another owner.
    assert_eq!(
        edited["layers"][text_index]["content"]["text"],
        original_layer["content"]["text"]
    );
    assert_eq!(
        edited["layers"][text_index]["mask"]["content"]["text"],
        "Kök maske"
    );
    assert_eq!(
        edited["compositions"][0]["layers"][0]["content"]["text"],
        "İçerik — yeni"
    );
    assert_eq!(
        edited["compositions"][0]["layers"][0]["mask"]["content"]["text"],
        "İç maske"
    );
    assert_eq!(
        edited["compositions"][1]["layers"][0]["content"]["text"],
        original_layer["content"]["text"]
    );
    assert_eq!(fs::read(&source).unwrap(), original);
    assert_success(run(&root, &["validate", output.to_str().unwrap()]));

    for (name, operation) in [
        (
            "missing-owner",
            json!({"type":"set_scoped_text","id":"title","composition":"missing","text":"x"}),
        ),
        (
            "missing-mask",
            json!({"type":"set_scoped_text","id":"title","composition":"control","mask":true,"text":"x"}),
        ),
        (
            "wrong-content",
            json!({"type":"set_scoped_text","id":"orb","text":"x"}),
        ),
    ] {
        fs::write(
            &ops,
            serde_json::to_vec(&json!({"version":1,"operations":[operation]})).unwrap(),
        )
        .unwrap();
        let rejected = dir.join(format!("{name}.json"));
        // The failure path must neither publish a result nor mutate the source.
        assert!(
            !run(
                &root,
                &[
                    "edit",
                    source.to_str().unwrap(),
                    "--ops",
                    ops.to_str().unwrap(),
                    "--output",
                    rejected.to_str().unwrap()
                ]
            )
            .status
            .success()
        );
        assert!(!rejected.exists());
        assert_eq!(fs::read(&source).unwrap(), original);
    }
}

#[test]
fn scoped_animation_tracks_edit_composition_and_preserve_other_owners() {
    let root = TestRoot::new();
    let dir = root.path("project-scoped-tracks");
    assert_success(run(
        &root,
        &[
            "project",
            "new",
            dir.to_str().unwrap(),
            "--style",
            "flat-vector",
        ],
    ));
    let source = dir.join("scene.json");
    let mut scene: Value = serde_json::from_slice(&fs::read(&source).unwrap()).unwrap();
    let title = scene["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|layer| layer["id"] == "title")
        .unwrap()
        .clone();
    scene["compositions"] = json!([
        {"id":"target","width":scene["width"],"height":scene["height"],"duration_frames":scene["duration_frames"],"background":[0,0,0,0],"layers":[title]},
        {"id":"control","width":scene["width"],"height":scene["height"],"duration_frames":scene["duration_frames"],"background":[0,0,0,0],"layers":[title]}
    ]);
    let original = serde_json::to_vec(&scene).unwrap();
    fs::write(&source, &original).unwrap();
    let x =
        json!({"property":"x","keyframes":[{"frame":0,"value":50.0},{"frame":90,"value":260.0}]});
    let opacity = json!({"property":"opacity","keyframes":[{"frame":0,"value":0.0},{"frame":60,"value":1.0}]});
    let ops = root.path("scoped-tracks-ops.json");
    fs::write(
        &ops,
        serde_json::to_vec(&json!({"version":1,"operations":[
            {"type":"replace_scoped_track","id":"title","composition":"target","track":x},
            {"type":"add_scoped_track","id":"title","composition":"target","track":opacity}
        ]}))
        .unwrap(),
    )
    .unwrap();
    let output = dir.join("with-tracks.json");
    assert_success(run(
        &root,
        &[
            "edit",
            source.to_str().unwrap(),
            "--ops",
            ops.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ],
    ));
    let edited: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
    // The target's local tracks change; the identically named control does not.
    let target = edited["compositions"][0]["layers"][0]["animations"]
        .as_array()
        .unwrap();
    assert_eq!(target.len(), 2);
    assert_eq!(target[0]["keyframes"][1]["value"].as_f64(), Some(260.0));
    assert_eq!(target[1]["property"], "opacity");
    assert_eq!(
        edited["compositions"][1]["layers"][0]["animations"],
        scene["compositions"][1]["layers"][0]["animations"]
    );
    assert_eq!(fs::read(&source).unwrap(), original);
    fs::write(
        &ops,
        serde_json::to_vec(&json!({"version":1,"operations":[
            {"type":"remove_scoped_track","id":"title","composition":"target","property":"opacity"}
        ]}))
        .unwrap(),
    )
    .unwrap();
    let removed = dir.join("removed-track.json");
    assert_success(run(
        &root,
        &[
            "edit",
            output.to_str().unwrap(),
            "--ops",
            ops.to_str().unwrap(),
            "--output",
            removed.to_str().unwrap(),
        ],
    ));
    let edited_again: Value = serde_json::from_slice(&fs::read(&removed).unwrap()).unwrap();
    assert_eq!(
        edited_again["compositions"][0]["layers"][0]["animations"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_success(run(&root, &["validate", removed.to_str().unwrap()]));
    for (name, operation) in [
        (
            "duplicate",
            json!({"type":"add_scoped_track","id":"title","composition":"target","track":x}),
        ),
        (
            "missing-track",
            json!({"type":"remove_scoped_track","id":"title","composition":"target","property":"opacity"}),
        ),
        (
            "missing-owner",
            json!({"type":"replace_scoped_track","id":"title","composition":"absent","track":x}),
        ),
    ] {
        // A failure after a valid first operation must roll back the whole request.
        let request = json!({"version":1,"operations":[{"type":"set_scoped_text","id":"title","composition":"target","text":"temporary"},operation]});
        fs::write(&ops, serde_json::to_vec(&request).unwrap()).unwrap();
        let rejected = dir.join(format!("{name}.json"));
        assert!(
            !run(
                &root,
                &[
                    "edit",
                    source.to_str().unwrap(),
                    "--ops",
                    ops.to_str().unwrap(),
                    "--output",
                    rejected.to_str().unwrap()
                ]
            )
            .status
            .success()
        );
        assert!(!rejected.exists());
        assert_eq!(fs::read(&source).unwrap(), original);
    }
}

#[test]
fn composition_lifecycle_and_references_are_transactional() {
    let root = TestRoot::new();
    let dir = root.path("composition-project");
    assert_success(run(
        &root,
        &[
            "project",
            "new",
            dir.to_str().unwrap(),
            "--style",
            "flat-vector",
        ],
    ));
    let source = dir.join("scene.json");
    let original = fs::read(&source).unwrap();
    let scene: Value = serde_json::from_slice(&original).unwrap();
    let definition = json!({"id":"chapter","width":scene["width"],"height":scene["height"],
        "duration_frames":scene["duration_frames"],"background":[0,0,0,0],
        "layers":[{"id":"card","content":{"type":"rect","width":120,"height":80},"color":[1,0,0,1]}]});
    let instance = json!({"id":"chapter-instance","content":{"type":"composition","composition":"chapter"},"color":[1,1,1,1]});
    let ops = root.path("composition-ops.json");
    let output = dir.join("with-chapter.json");
    // A definition and its first reference can be added in one validated transaction.
    fs::write(
        &ops,
        serde_json::to_vec(&json!({"version":1,"operations":[
            {"type":"add_composition","composition":definition},
            {"type":"add_layer","layer":instance}
        ]}))
        .unwrap(),
    )
    .unwrap();
    assert_success(run(
        &root,
        &[
            "edit",
            source.to_str().unwrap(),
            "--ops",
            ops.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ],
    ));
    let added: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
    assert_eq!(added["compositions"][0]["id"], "chapter");
    assert_eq!(
        added["layers"].as_array().unwrap().last().unwrap()["content"]["composition"],
        "chapter"
    );
    assert_eq!(fs::read(&source).unwrap(), original);
    let mut replacement = definition.clone();
    replacement["layers"][0]["color"] = json!([0, 0, 1, 1]);
    fs::write(
        &ops,
        serde_json::to_vec(&json!({"version":1,"operations":[
            {"type":"replace_composition","composition":replacement}
        ]}))
        .unwrap(),
    )
    .unwrap();
    let replaced = dir.join("replaced-chapter.json");
    assert_success(run(
        &root,
        &[
            "edit",
            output.to_str().unwrap(),
            "--ops",
            ops.to_str().unwrap(),
            "--output",
            replaced.to_str().unwrap(),
        ],
    ));
    let replaced_value: Value = serde_json::from_slice(&fs::read(&replaced).unwrap()).unwrap();
    assert_eq!(
        replaced_value["compositions"][0]["layers"][0]["color"][2].as_f64(),
        Some(1.0)
    );
    assert_success(run(&root, &["validate", replaced.to_str().unwrap()]));
    for (name, operation) in [
        (
            "duplicate",
            json!({"type":"add_composition","composition":definition}),
        ),
        (
            "missing",
            json!({"type":"remove_composition","id":"missing"}),
        ),
        (
            "still-referenced",
            json!({"type":"remove_composition","id":"chapter"}),
        ),
        (
            "cycle",
            json!({"type":"replace_composition","composition":{
                "id":"chapter","width":scene["width"],"height":scene["height"],"duration_frames":scene["duration_frames"],
                "background":[0,0,0,0],"layers":[{"id":"loop","content":{"type":"composition","composition":"chapter"},"color":[1,1,1,1]}]
            }}),
        ),
    ] {
        let before = fs::read(&output).unwrap();
        fs::write(
            &ops,
            serde_json::to_vec(&json!({"version":1,"operations":[operation]})).unwrap(),
        )
        .unwrap();
        let rejected = dir.join(format!("{name}.json"));
        // No rejected composition operation may publish or modify its source.
        assert!(
            !run(
                &root,
                &[
                    "edit",
                    output.to_str().unwrap(),
                    "--ops",
                    ops.to_str().unwrap(),
                    "--output",
                    rejected.to_str().unwrap()
                ]
            )
            .status
            .success()
        );
        assert!(!rejected.exists());
        assert_eq!(fs::read(&output).unwrap(), before);
    }
    fs::write(
        &ops,
        serde_json::to_vec(&json!({"version":1,"operations":[
            {"type":"remove_layer","id":"chapter-instance"},
            {"type":"remove_composition","id":"chapter"}
        ]}))
        .unwrap(),
    )
    .unwrap();
    let removed = dir.join("without-chapter.json");
    assert_success(run(
        &root,
        &[
            "edit",
            replaced.to_str().unwrap(),
            "--ops",
            ops.to_str().unwrap(),
            "--output",
            removed.to_str().unwrap(),
        ],
    ));
    let final_scene: Value = serde_json::from_slice(&fs::read(&removed).unwrap()).unwrap();
    assert!(
        final_scene["compositions"]
            .as_array()
            .is_none_or(Vec::is_empty)
    );
    assert_success(run(&root, &["validate", removed.to_str().unwrap()]));
}
