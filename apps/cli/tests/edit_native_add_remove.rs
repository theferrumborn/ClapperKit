//! CLI publication and rollback for native 3D object, material and mesh edits.
use rve_project::scene_edit::{EDIT_REQUEST_VERSION, EditOperation, EditRequest};
use rve_scene::{Content, Scene, scene3d::Scene3d};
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
        // Keep every test-owned file and child-process cache on the project SSD.
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "cli-native-add-remove-{}-{}",
                std::process::id(),
                NEXT_ROOT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(root.join("tmp")).unwrap();
        fs::create_dir_all(root.join("cache")).unwrap();
        Self(root)
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for TestRoot {
    fn drop(&mut self) {
        // Only remove this test's unique directory.
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(root: &TestRoot, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .env("TMPDIR", root.path("tmp"))
        .env("XDG_CACHE_HOME", root.path("cache"))
        .output()
        .unwrap()
}

fn native(scene: &Scene) -> &Scene3d {
    match &scene.layers[0].content {
        Content::Scene3d { scene } => scene,
        _ => panic!("expected native geometry"),
    }
}

fn edit(root: &TestRoot, source: &Path, output: &Path, operations: Vec<EditOperation>) -> Output {
    let request = EditRequest {
        version: EDIT_REQUEST_VERSION,
        operations,
    };
    let request_path = root.path("ops.json");
    fs::write(&request_path, serde_json::to_vec_pretty(&request).unwrap()).unwrap();
    run(
        root,
        &[
            "edit",
            source.to_str().unwrap(),
            "--ops",
            request_path.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ],
    )
}

fn fixture(root: &TestRoot) -> (PathBuf, Vec<u8>, Scene) {
    let original = rve_scene::parse_scene_bytes(include_bytes!(
        "../../../examples/native3d-orbit/scene15-fixture.json"
    ))
    .unwrap();
    let scene = rve_scene::migrate_to_v22(&original).unwrap();
    let bytes = serde_json::to_vec_pretty(&scene).unwrap();
    let path = root.path("scene.json");
    fs::write(&path, &bytes).unwrap();
    (path, bytes, scene)
}

#[test]
fn cli_adds_and_removes_linked_native_elements_transactionally() {
    let root = TestRoot::new();
    let (source, original_bytes, original) = fixture(&root);
    let native = native(&original);
    let mut mesh = native.meshes[0].clone();
    mesh.id = "added-mesh".into();
    let mut material = native.materials[0].clone();
    material.id = "added-material".into();
    let mut object = native.objects[0].clone();
    object.id = "added-object".into();
    object.mesh = mesh.id.clone();
    object.material = material.id.clone();
    let added = root.path("added.json");
    let result = edit(
        &root,
        &source,
        &added,
        vec![
            EditOperation::AddNativeMesh {
                id: "native-geometry".into(),
                mesh: Box::new(mesh.clone()),
            },
            EditOperation::AddNativeMaterial {
                id: "native-geometry".into(),
                material: Box::new(material.clone()),
            },
            EditOperation::AddNativeObject {
                id: "native-geometry".into(),
                object: Box::new(object.clone()),
            },
        ],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let added_bytes = fs::read(&added).unwrap();
    let after = rve_scene::parse_scene_bytes(&added_bytes).unwrap();
    after.validate().unwrap();
    let mut expected = original.clone();
    let Content::Scene3d { scene } = &mut expected.layers[0].content else {
        unreachable!()
    };
    let expected_native = std::sync::Arc::make_mut(scene);
    expected_native.meshes.push(mesh);
    expected_native.materials.push(material);
    expected_native.objects.push(object);
    assert_eq!(after, expected);
    assert_eq!(fs::read(&source).unwrap(), original_bytes);

    // A dangling object reference must reject publication without altering either input.
    let invalid = root.path("dangling.json");
    let failure = edit(
        &root,
        &added,
        &invalid,
        vec![EditOperation::RemoveNativeMesh {
            id: "native-geometry".into(),
            mesh_id: "added-mesh".into(),
        }],
    );
    assert!(!failure.status.success());
    assert!(!invalid.exists());
    assert_eq!(fs::read(&added).unwrap(), added_bytes);
    assert_eq!(fs::read(&source).unwrap(), original_bytes);

    // Removing the object first allows its now-unreferenced dependencies to be removed.
    let removed = root.path("removed.json");
    let result = edit(
        &root,
        &added,
        &removed,
        vec![
            EditOperation::RemoveNativeObject {
                id: "native-geometry".into(),
                object_id: "added-object".into(),
            },
            EditOperation::RemoveNativeMesh {
                id: "native-geometry".into(),
                mesh_id: "added-mesh".into(),
            },
            EditOperation::RemoveNativeMaterial {
                id: "native-geometry".into(),
                material_id: "added-material".into(),
            },
        ],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let restored = rve_scene::parse_scene_bytes(&fs::read(&removed).unwrap()).unwrap();
    assert_eq!(restored, original);
    let validated = run(&root, &["validate", removed.to_str().unwrap()]);
    assert!(validated.status.success());
}

#[test]
fn cli_duplicate_and_missing_native_targets_do_not_publish() {
    let root = TestRoot::new();
    let (source, source_bytes, scene) = fixture(&root);
    let duplicate = native(&scene).meshes[0].clone();
    // Each failed transaction has a distinct path, so accidental publication is observable.
    for (name, operations) in [
        (
            "duplicate.json",
            vec![EditOperation::AddNativeMesh {
                id: "native-geometry".into(),
                mesh: Box::new(duplicate),
            }],
        ),
        (
            "missing.json",
            vec![EditOperation::RemoveNativeObject {
                id: "native-geometry".into(),
                object_id: "absent-object".into(),
            }],
        ),
    ] {
        let output = root.path(name);
        let result = edit(&root, &source, &output, operations);
        assert!(!result.status.success(), "unexpected success: {name}");
        assert!(!output.exists());
        assert_eq!(fs::read(&source).unwrap(), source_bytes);
    }
}
