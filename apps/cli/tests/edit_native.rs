use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

use rve_scene::Content;

static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

struct TestRoot(PathBuf);

impl TestRoot {
    fn new() -> Self {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "cli-edit-native-{}-{}",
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
        // Remove only this test's uniquely named SSD-local fixture directory.
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(root: &TestRoot, args: &[&str]) -> Output {
    // Direct CLI subprocesses use the SSD-local temporary and cache directories.
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .env("TMPDIR", root.path("tmp"))
        .env("XDG_CACHE_HOME", root.path("cache"))
        .output()
        .unwrap()
}

fn source_fixture(root: &TestRoot) -> (PathBuf, Vec<u8>, rve_scene::Scene) {
    let scene_path = root.path("scene.json");
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/native3d-orbit/scene.json");
    fs::copy(fixture, &scene_path).unwrap();
    let source_bytes = fs::read(&scene_path).unwrap();
    // Admit the checked-in, asset-free 3D fixture through the exact public scene parser.
    let scene = rve_scene::parse_scene_bytes(&source_bytes).unwrap();
    (scene_path, source_bytes, scene)
}

fn request_with_operations(operations: Vec<String>) -> String {
    format!(
        "{{\"version\":1,\"operations\":[{}]}}",
        operations.join(",")
    )
}

fn edit_operation(kind: &str, id: &str, payload_name: &str, payload: &str) -> String {
    // Serialize IDs independently so quotes, slashes, and control characters remain valid JSON.
    let id_json = serde_json::to_string(id).unwrap();
    format!(
        "{{\"type\":{},\"id\":{},\"{}\":{}}}",
        serde_json::to_string(kind).unwrap(),
        id_json,
        payload_name,
        payload
    )
}

fn write_request(root: &TestRoot, request: &str) -> PathBuf {
    let operations_path = root.path("edit.json");
    fs::write(&operations_path, request).unwrap();
    operations_path
}

fn invoke_edit(root: &TestRoot, scene_path: &Path, ops_path: &Path, output_path: &Path) -> Output {
    run(
        root,
        &[
            "edit",
            scene_path.to_str().unwrap(),
            "--ops",
            ops_path.to_str().unwrap(),
            "--output",
            output_path.to_str().unwrap(),
        ],
    )
}

#[test]
fn native_camera_object_and_material_replacements_round_trip_through_cli() {
    let root = TestRoot::new();
    let (scene_path, source_bytes, scene) = source_fixture(&root);
    let native = match &scene.layers[0].content {
        Content::Scene3d { scene } => scene.as_ref(),
        _ => panic!("native3d-orbit fixture must begin with native 3D content"),
    };
    let mut camera = native.camera.clone();
    camera.pose.translation = [2.25, -0.5, 1.75];
    let mut object = native.objects[0].clone();
    object.transform.translation = [-1.25, 0.375, -3.5];
    let mut material = native.materials[0].clone();
    material.base_rgba = [0.17, 0.43, 0.91, 0.82];
    material.diffuse = 0.625;

    let operations = vec![
        edit_operation(
            "replace_native_camera",
            "native-geometry",
            "camera",
            &serde_json::to_string(&camera).unwrap(),
        ),
        edit_operation(
            "replace_native_object",
            "native-geometry",
            "object",
            &serde_json::to_string(&object).unwrap(),
        ),
        edit_operation(
            "replace_native_material",
            "native-geometry",
            "material",
            &serde_json::to_string(&material).unwrap(),
        ),
    ];
    let ops_path = write_request(&root, &request_with_operations(operations));
    let output_path = root.path("edited-scene.json");

    let output = invoke_edit(&root, &scene_path, &ops_path, &output_path);
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    // Re-admit the CLI's actual serialized output through the public exact parser.
    let edited_bytes = fs::read(&output_path).unwrap();
    let edited = rve_scene::parse_scene_bytes(&edited_bytes).unwrap();
    assert_eq!(edited.schema_version, scene.schema_version);
    let edited_native = match &edited.layers[0].content {
        Content::Scene3d { scene } => scene.as_ref(),
        _ => panic!("edited layer should remain native 3D content"),
    };
    assert_eq!(
        edited_native.camera.pose.translation,
        camera.pose.translation
    );
    let edited_object = edited_native
        .objects
        .iter()
        .find(|item| item.id == object.id)
        .unwrap();
    assert_eq!(
        edited_object.transform.translation,
        object.transform.translation
    );
    let edited_material = edited_native
        .materials
        .iter()
        .find(|item| item.id == material.id)
        .unwrap();
    assert_eq!(edited_material.base_rgba, material.base_rgba);
    assert_eq!(
        edited_material.diffuse.to_bits(),
        material.diffuse.to_bits()
    );
    assert_eq!(fs::read(&scene_path).unwrap(), source_bytes);
}

#[test]
fn failed_native_replacement_and_wrong_layer_leave_source_and_output_unmodified() {
    let root = TestRoot::new();
    let (scene_path, _, mut scene) = source_fixture(&root);
    let mut non_native_layer = scene.layers[0].clone();
    non_native_layer.id = "ordinary-layer-\"quoted\"".to_owned();
    non_native_layer.content = Content::Rect {
        width: 12.0,
        height: 8.0,
        radius: 0.0,
    };
    scene.layers.push(non_native_layer);
    let scene_bytes = serde_json::to_vec(&scene).unwrap();
    // Confirm this synthesized non-native layer still forms a valid exact-parser fixture.
    let scene = rve_scene::parse_scene_bytes(&scene_bytes).unwrap();
    fs::write(&scene_path, &scene_bytes).unwrap();
    let native = match &scene.layers[0].content {
        Content::Scene3d { scene } => scene.as_ref(),
        _ => panic!("native3d-orbit fixture must begin with native 3D content"),
    };
    let mut camera = native.camera.clone();
    camera.pose.translation = [4.0, 5.0, 6.0];
    let mut missing_object = native.objects[0].clone();
    missing_object.id = "no-such-native-object".to_owned();
    let output_path = root.path("must-not-exist.json");

    // The first replacement succeeds on the private candidate; the missing second target must roll it back.
    let invalid_ops = write_request(
        &root,
        &request_with_operations(vec![
            edit_operation(
                "replace_native_camera",
                "native-geometry",
                "camera",
                &serde_json::to_string(&camera).unwrap(),
            ),
            edit_operation(
                "replace_native_object",
                "native-geometry",
                "object",
                &serde_json::to_string(&missing_object).unwrap(),
            ),
        ]),
    );
    let invalid_output = invoke_edit(&root, &scene_path, &invalid_ops, &output_path);
    assert!(!invalid_output.status.success());
    assert!(!output_path.exists());
    assert_eq!(fs::read(&scene_path).unwrap(), scene_bytes);

    // This valid camera payload targets a JSON-escaped ordinary layer ID and must fail before publication.
    let wrong_layer_ops = write_request(
        &root,
        &request_with_operations(vec![edit_operation(
            "replace_native_camera",
            "ordinary-layer-\"quoted\"",
            "camera",
            &serde_json::to_string(&camera).unwrap(),
        )]),
    );
    let wrong_layer_output = invoke_edit(&root, &scene_path, &wrong_layer_ops, &output_path);
    assert!(!wrong_layer_output.status.success());
    assert!(!output_path.exists());
    assert_eq!(fs::read(&scene_path).unwrap(), scene_bytes);
}

#[test]
fn scoped_native_camera_edit_targets_owner_and_mask_transactionally() {
    use serde_json::{Value, json};

    let root = TestRoot::new();
    let (scene_path, _, _) = source_fixture(&root);
    let mut scene: Value = serde_json::from_slice(&fs::read(&scene_path).unwrap()).unwrap();
    let native_layer = scene["layers"][0].clone();
    scene["layers"][0]["mask"] = json!({"content":native_layer["content"]});
    scene["compositions"] = json!([{
        "id":"child", "width":320, "height":180,
        "duration_frames":scene["duration_frames"], "background":[0,0,0,0],
        "layers":[native_layer]
    }]);
    let original = serde_json::to_vec(&scene).unwrap();
    fs::write(&scene_path, &original).unwrap();
    let camera = scene["layers"][0]["content"]["scene"]["camera"].clone();
    let mut mask_camera = camera.clone();
    mask_camera["pose"]["translation"][0] = json!(0.5);
    let mut child_camera = camera.clone();
    child_camera["pose"]["translation"][0] = json!(1.0);
    let operations = json!({"version":1,"operations":[
        {"type":"replace_scoped_native_camera","id":"native-geometry","mask":true,"camera":mask_camera},
        {"type":"replace_scoped_native_camera","id":"native-geometry","composition":"child","camera":child_camera}
    ]});
    let ops = write_request(&root, &operations.to_string());
    let output_path = root.path("scoped-camera.json");
    let output = invoke_edit(&root, &scene_path, &ops, &output_path);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let edited: Value = serde_json::from_slice(&fs::read(&output_path).unwrap()).unwrap();
    let parse_camera = |value: &Value| -> rve_scene::scene3d::Camera3d {
        serde_json::from_value(value.clone()).unwrap()
    };
    // Identical IDs in separate owners and masks must not redirect the update.
    assert_eq!(
        parse_camera(&edited["layers"][0]["content"]["scene"]["camera"]),
        parse_camera(&camera)
    );
    assert_eq!(
        parse_camera(&edited["layers"][0]["mask"]["content"]["scene"]["camera"]),
        parse_camera(&mask_camera)
    );
    assert_eq!(
        parse_camera(&edited["compositions"][0]["layers"][0]["content"]["scene"]["camera"]),
        parse_camera(&child_camera)
    );
    assert_eq!(fs::read(&scene_path).unwrap(), original);
    assert!(
        run(&root, &["validate", output_path.to_str().unwrap()])
            .status
            .success()
    );

    let mut invalid_camera = camera.clone();
    invalid_camera["near"] = json!(-1.0);
    for (name, operation) in [
        (
            "missing-owner",
            json!({"type":"replace_scoped_native_camera","id":"native-geometry","composition":"missing","camera":camera}),
        ),
        (
            "missing-mask",
            json!({"type":"replace_scoped_native_camera","id":"native-geometry","composition":"child","mask":true,"camera":camera}),
        ),
        (
            "invalid-camera",
            json!({"type":"replace_scoped_native_camera","id":"native-geometry","composition":"child","camera":invalid_camera}),
        ),
    ] {
        let ops = write_request(
            &root,
            &json!({"version":1,"operations":[operation]}).to_string(),
        );
        let rejected = root.path(&format!("{name}.json"));
        // Failed edits never publish a partial scene or modify the source.
        assert!(
            !invoke_edit(&root, &scene_path, &ops, &rejected)
                .status
                .success()
        );
        assert!(!rejected.exists());
        assert_eq!(fs::read(&scene_path).unwrap(), original);
    }
}

#[test]
fn scoped_native_resources_change_only_selected_owners_and_reject_partial_edits() {
    use serde_json::{Value, json};
    let root = TestRoot::new();
    let (scene_path, _, _) = source_fixture(&root);
    let mut scene: Value = serde_json::from_slice(&fs::read(&scene_path).unwrap()).unwrap();
    let native_layer = scene["layers"][0].clone();
    scene["layers"][0]["mask"] = json!({"content":native_layer["content"]});
    scene["compositions"] = json!([{
        "id":"child", "width":320, "height":180,
        "duration_frames":scene["duration_frames"], "background":[0,0,0,0],
        "layers":[native_layer]
    }]);
    let original = serde_json::to_vec(&scene).unwrap();
    fs::write(&scene_path, &original).unwrap();
    let native = &scene["layers"][0]["content"]["scene"];
    let mut object = native["objects"][0].clone();
    object["transform"]["translation"][0] = json!(0.5);
    let mut material = native["materials"][0].clone();
    material["diffuse"] = json!(0.5);
    let mut mesh = native["meshes"][0].clone();
    mesh["source"]["radius"] = json!(0.5);
    let operations = json!([
        {"type":"replace_scoped_native_object","id":"native-geometry","composition":"child","object":object},
        {"type":"replace_scoped_native_material","id":"native-geometry","mask":true,"material":material},
        {"type":"replace_scoped_native_mesh","id":"native-geometry","composition":"child","mesh":mesh}
    ]);
    let ops = write_request(
        &root,
        &json!({"version":1,"operations":operations}).to_string(),
    );
    let output_path = root.path("scoped-resources.json");
    let output = invoke_edit(&root, &scene_path, &ops, &output_path);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let edited: Value = serde_json::from_slice(&fs::read(&output_path).unwrap()).unwrap();
    // Identical IDs in the root, its mask, and the composition must remain distinct.
    let original_typed = rve_scene::parse_scene_bytes(&original).unwrap();
    let edited_typed = rve_scene::parse_scene_bytes(&fs::read(&output_path).unwrap()).unwrap();
    assert_eq!(
        edited_typed.layers[0].content,
        original_typed.layers[0].content
    );
    assert_eq!(
        edited["layers"][0]["mask"]["content"]["scene"]["materials"][0]["diffuse"],
        json!(0.5)
    );
    assert_eq!(
        edited["compositions"][0]["layers"][0]["content"]["scene"]["objects"][0]["transform"]["translation"]
            [0],
        json!(0.5)
    );
    assert_eq!(
        edited["compositions"][0]["layers"][0]["content"]["scene"]["meshes"][0]["source"]["radius"],
        json!(0.5)
    );
    assert_eq!(fs::read(&scene_path).unwrap(), original);
    // A later bad selection must not publish the earlier valid mutation.
    let invalid = json!({"version":1,"operations":[operations[0],
        {"type":"replace_scoped_native_material","id":"native-geometry","composition":"child","mask":true,"material":material}]});
    let invalid_ops = write_request(&root, &invalid.to_string());
    let rejected = root.path("scoped-resources-invalid.json");
    assert!(
        !invoke_edit(&root, &scene_path, &invalid_ops, &rejected)
            .status
            .success()
    );
    assert!(!rejected.exists());
    assert_eq!(fs::read(&scene_path).unwrap(), original);
}
