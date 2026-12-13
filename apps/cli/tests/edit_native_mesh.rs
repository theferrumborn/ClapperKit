//! The CLI replaces an existing native mesh while preserving editable scene state.
use rve_project::scene_edit::{EDIT_REQUEST_VERSION, EditOperation, EditRequest};
use rve_scene::scene3d::{Mesh3d, MeshSource3d, Vertex3d};
use rve_scene::{Content, Scene};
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
                "cli-edit-native-mesh-{}-{}",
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
        // Remove only this test's uniquely named SSD-local directory.
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(root: &TestRoot, args: &[&str]) -> Output {
    // All child process temporary/cache files stay in the fixture on KIOXIA.
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .env("TMPDIR", root.path("tmp"))
        .env("XDG_CACHE_HOME", root.path("cache"))
        .output()
        .unwrap()
}

fn fixture(root: &TestRoot) -> (PathBuf, Vec<u8>, Scene) {
    let original = rve_scene::parse_scene_bytes(include_bytes!(
        "../../../examples/native3d-orbit/scene15-fixture.json"
    ))
    .unwrap();
    // Use explicit migration so new decimal mesh data has the exact numeric wire policy.
    let scene = rve_scene::migrate_to_v22(&original).unwrap();
    let bytes = serde_json::to_vec_pretty(&scene).unwrap();
    assert_eq!(rve_scene::parse_scene_bytes(&bytes).unwrap(), scene);
    let path = root.path("scene.json");
    fs::write(&path, &bytes).unwrap();
    (path, bytes, scene)
}

fn native(scene: &Scene) -> &rve_scene::scene3d::Scene3d {
    match &scene.layers[0].content {
        Content::Scene3d { scene } => scene,
        _ => panic!("fixture must contain native geometry"),
    }
}

fn replacement(id: &str) -> Mesh3d {
    Mesh3d {
        id: id.into(),
        source: MeshSource3d::Indexed {
            vertices: vec![
                Vertex3d {
                    position: [-0.5, -0.5, 0.0],
                    normal: [0.0, 0.0, 1.0],
                    color: [1.0, 0.25, 0.0, 1.0],
                },
                Vertex3d {
                    position: [0.5, -0.5, 0.0],
                    normal: [0.0, 0.0, 1.0],
                    color: [0.0, 1.0, 0.5, 1.0],
                },
                Vertex3d {
                    position: [0.0, 0.5, 0.0],
                    normal: [0.0, 0.0, 1.0],
                    color: [0.5, 0.0, 1.0, 1.0],
                },
            ],
            triangles: vec![[0, 1, 2]],
        },
    }
}

fn write_request(root: &TestRoot, layer: &str, mesh: Mesh3d) -> PathBuf {
    let request = EditRequest {
        version: EDIT_REQUEST_VERSION,
        operations: vec![EditOperation::ReplaceNativeMesh {
            id: layer.into(),
            mesh: Box::new(mesh),
        }],
    };
    let path = root.path("edit.json");
    fs::write(&path, serde_json::to_vec_pretty(&request).unwrap()).unwrap();
    path
}

fn edit(root: &TestRoot, source: &Path, request: &Path, output: &Path) -> Output {
    run(
        root,
        &[
            "edit",
            source.to_str().unwrap(),
            "--ops",
            request.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ],
    )
}

#[test]
fn native_mesh_replacement_round_trips_and_preserves_source_and_existing_output() {
    let root = TestRoot::new();
    let (source, source_bytes, before) = fixture(&root);
    let mesh_id = native(&before).meshes[0].id.clone();
    let mesh = replacement(&mesh_id);
    let request = write_request(&root, "native-geometry", mesh.clone());
    let output_path = root.path("edited.json");
    let output = edit(&root, &source, &request, &output_path);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let output_bytes = fs::read(&output_path).unwrap();
    // Re-admit the published bytes and compare the complete expected scene, not just a mesh count.
    let after = rve_scene::parse_scene_bytes(&output_bytes).unwrap();
    after.validate().unwrap();
    let mut expected = before.clone();
    let Content::Scene3d { scene } = &mut expected.layers[0].content else {
        unreachable!()
    };
    std::sync::Arc::make_mut(scene).meshes[0] = mesh;
    assert_eq!(after, expected);
    let validated = run(&root, &["validate", output_path.to_str().unwrap()]);
    assert!(validated.status.success());
    assert_eq!(fs::read(&source).unwrap(), source_bytes);

    // A repeated edit must refuse to overwrite the existing scene and preserve both byte streams.
    let repeat = edit(&root, &source, &request, &output_path);
    assert!(!repeat.status.success());
    assert_eq!(fs::read(&output_path).unwrap(), output_bytes);
    assert_eq!(fs::read(&source).unwrap(), source_bytes);
}

#[test]
fn invalid_topology_and_missing_targets_publish_no_scene() {
    let root = TestRoot::new();
    let (source, source_bytes, before) = fixture(&root);
    let mesh_id = native(&before).meshes[0].id.clone();
    let mut invalid = replacement(&mesh_id);
    let MeshSource3d::Indexed { triangles, .. } = &mut invalid.source else {
        unreachable!()
    };
    triangles[0][2] = 99;
    // Each failure gets a fresh output path so lack of publication is observable.
    for (name, layer, mesh) in [
        ("invalid-topology.json", "native-geometry", invalid),
        (
            "missing-mesh.json",
            "native-geometry",
            replacement("absent-mesh"),
        ),
        ("missing-layer.json", "absent-layer", replacement(&mesh_id)),
    ] {
        let request = write_request(&root, layer, mesh);
        let output_path = root.path(name);
        let output = edit(&root, &source, &request, &output_path);
        assert!(
            !output.status.success(),
            "unexpected success for {name}: {}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(!output_path.exists());
        assert_eq!(fs::read(&source).unwrap(), source_bytes);
    }
}
