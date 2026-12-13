use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

struct TestRoot(PathBuf);

impl TestRoot {
    fn new() -> Self {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "cli-edit-skin-joint-{}-{}",
                std::process::id(),
                NEXT_ROOT.fetch_add(1, Ordering::Relaxed)
            ));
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
        // Remove only this uniquely named SSD-local test directory.
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(root: &TestRoot, args: &[&str]) -> Output {
    // Keep CLI scratch files and caches on the KIOXIA project volume.
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .env("TMPDIR", root.path("tmp"))
        .env("XDG_CACHE_HOME", root.path("cache"))
        .output()
        .unwrap()
}

fn fixture(root: &TestRoot) -> (PathBuf, Vec<u8>, Value) {
    let project = root.path("project");
    let assets = project.join("assets");
    fs::create_dir_all(&assets).unwrap();
    let fixture_dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/kinetic-bloom");
    fs::copy(
        fixture_dir.join("scene22-fixture.json"),
        project.join("scene.json"),
    )
    .unwrap();
    fs::copy(
        fixture_dir.join("assets/NotoSans-Regular.ttf"),
        assets.join("NotoSans-Regular.ttf"),
    )
    .unwrap();
    let scene_path = project.join("scene.json");
    let bytes = fs::read(&scene_path).unwrap();
    let scene = serde_json::from_slice(&bytes).unwrap();
    (scene_path, bytes, scene)
}

fn joint(scene: &Value, index: usize) -> Value {
    scene["layers"][0]["content"]["scene"]["meshes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|mesh| mesh["id"] == "bloom")
        .unwrap()["source"]["skin"]["joints"][index]
        .clone()
}

fn operation(mesh_id: &str, joint_index: usize, joint: Value) -> Value {
    json!({
        "type": "replace_native_skin_joint",
        "id": "sculpture",
        "mesh_id": mesh_id,
        "joint_index": joint_index,
        "joint": joint,
    })
}

fn write_request(root: &TestRoot, name: &str, operations: Value) -> PathBuf {
    let path = root.path(&format!("{name}.json"));
    fs::write(
        &path,
        serde_json::to_vec(&json!({"version": 1, "operations": operations})).unwrap(),
    )
    .unwrap();
    path
}

fn edit(root: &TestRoot, source: &Path, ops: &Path, output: &Path) -> Output {
    run(
        root,
        &[
            "edit",
            source.to_str().unwrap(),
            "--ops",
            ops.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ],
    )
}

#[test]
fn cli_edits_scene22_skin_joint_and_validates_exclusive_output() {
    let root = TestRoot::new();
    let (scene_path, source_bytes, source) = fixture(&root);
    let mut changed_joint = joint(&source, 1);
    let original_x = changed_joint["transform"]["translation"][0]
        .as_f64()
        .unwrap();
    changed_joint["transform"]["translation"][0] = json!(original_x + 0.125);
    let ops = write_request(
        &root,
        "replace-joint",
        json!([operation("bloom", 1, changed_joint.clone())]),
    );
    let output_path = scene_path.parent().unwrap().join("edited-scene.json");

    let result = edit(&root, &scene_path, &ops, &output_path);
    assert!(
        result.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(fs::read(&scene_path).unwrap(), source_bytes);
    // Compare typed exact-decimal values; generic JSON distinguishes 0 from 0.0.
    let edited = rve_scene::parse_scene_bytes(&fs::read(&output_path).unwrap()).unwrap();
    assert_eq!(edited.schema_version, 22);
    let request = rve_project::scene_edit::parse_edit_request(&fs::read(&ops).unwrap()).unwrap();
    let rve_project::scene_edit::EditOperation::ReplaceNativeSkinJoint {
        joint: expected, ..
    } = &request.operations[0]
    else {
        panic!("joint operation expected")
    };
    let rve_scene::Content::Scene3d { scene } = &edited
        .layers
        .iter()
        .find(|layer| layer.id == "sculpture")
        .unwrap()
        .content
    else {
        panic!("native scene expected")
    };
    let mesh = scene.meshes.iter().find(|mesh| mesh.id == "bloom").unwrap();
    let rve_scene::scene3d::MeshSource3d::SkinnedIndexed { skin, .. } = &mesh.source else {
        panic!("skinned source expected")
    };
    assert_eq!(&skin.joints[1], expected.as_ref());

    let validated = run(&root, &["validate", output_path.to_str().unwrap()]);
    assert!(
        validated.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&validated.stdout),
        String::from_utf8_lossy(&validated.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&validated.stdout).unwrap()["valid"],
        true
    );

    // Exclusive publication must not replace an output owned by another process.
    let sentinel_path = scene_path.parent().unwrap().join("preexisting.json");
    let sentinel = b"owned output";
    fs::write(&sentinel_path, sentinel).unwrap();
    let collision = edit(&root, &scene_path, &ops, &sentinel_path);
    assert!(!collision.status.success());
    assert_eq!(fs::read(&sentinel_path).unwrap(), sentinel);
    assert_eq!(fs::read(&scene_path).unwrap(), source_bytes);
}

#[test]
fn rejected_skin_joint_edits_leave_source_and_exclusive_output_untouched() {
    let root = TestRoot::new();
    let (scene_path, source_bytes, source) = fixture(&root);
    let mut changed_joint = joint(&source, 1);
    changed_joint["transform"]["translation"][0] = json!(0.5);
    let mut invalid_parent = joint(&source, 1);
    invalid_parent["parent"] = json!(999);
    let failures = [
        operation("missing-mesh", 1, joint(&source, 1)),
        operation("bloom", 999, joint(&source, 1)),
        operation("seed", 0, joint(&source, 1)),
        operation("bloom", 1, invalid_parent),
    ];

    for (index, invalid) in failures.into_iter().enumerate() {
        let ops = write_request(
            &root,
            &format!("invalid-{index}"),
            // The valid first operation ensures later failure cannot publish partial edits.
            json!([operation("bloom", 1, changed_joint.clone()), invalid]),
        );
        let output_path = scene_path
            .parent()
            .unwrap()
            .join(format!("rejected-{index}.json"));
        let result = edit(&root, &scene_path, &ops, &output_path);
        assert!(!result.status.success());
        assert!(!output_path.exists());
        assert_eq!(fs::read(&scene_path).unwrap(), source_bytes);
    }
}

#[test]
fn scoped_skin_joint_updates_composition_without_changing_root() {
    let root = TestRoot::new();
    let (scene_path, _, mut source) = fixture(&root);
    let layer = source["layers"][0].clone();
    source["compositions"] = json!([{
        "id":"child", "width":source["width"], "height":source["height"],
        "duration_frames":source["duration_frames"], "background":[0,0,0,0],
        "layers":[layer]
    }]);
    let source_bytes = serde_json::to_vec(&source).unwrap();
    fs::write(&scene_path, &source_bytes).unwrap();
    let mut changed = joint(&source, 1);
    let previous = changed["transform"]["translation"][0].as_f64().unwrap();
    changed["transform"]["translation"][0] = json!(previous + 0.125);
    let operation = json!({"type":"replace_scoped_native_skin_joint","id":"sculpture",
        "composition":"child","mesh_id":"bloom","joint_index":1,"joint":changed});
    let ops = write_request(&root, "scoped-joint", json!([operation]));
    let output = scene_path.parent().unwrap().join("scoped-joint.json");
    let result = edit(&root, &scene_path, &ops, &output);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let edited: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
    // Verify matching root IDs were not modified when selecting a composition.
    let original_typed = rve_scene::parse_scene_bytes(&source_bytes).unwrap();
    let edited_typed = rve_scene::parse_scene_bytes(&fs::read(&output).unwrap()).unwrap();
    assert_eq!(
        edited_typed.layers[0].content,
        original_typed.layers[0].content
    );
    let child_meshes = edited["compositions"][0]["layers"][0]["content"]["scene"]["meshes"]
        .as_array()
        .unwrap();
    let edited_joint = &child_meshes
        .iter()
        .find(|mesh| mesh["id"] == "bloom")
        .unwrap()["source"]["skin"]["joints"][1];
    assert_eq!(
        edited_joint["transform"]["translation"][0],
        json!(previous + 0.125)
    );
    assert_eq!(fs::read(&scene_path).unwrap(), source_bytes);
    let invalid = json!({"type":"replace_scoped_native_skin_joint","id":"sculpture",
        "composition":"child","mesh_id":"bloom","joint_index":999,"joint":changed});
    let invalid_ops = write_request(&root, "invalid-scoped-joint", json!([operation, invalid]));
    let rejected = scene_path
        .parent()
        .unwrap()
        .join("rejected-scoped-joint.json");
    assert!(
        !edit(&root, &scene_path, &invalid_ops, &rejected)
            .status
            .success()
    );
    assert!(!rejected.exists());
    assert_eq!(fs::read(&scene_path).unwrap(), source_bytes);
}
