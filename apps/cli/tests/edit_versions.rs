use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

struct TestRoot(PathBuf);

impl TestRoot {
    fn new() -> Self {
        // Keep each fixture and child-process cache on the project SSD.
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "cli-edit-versions-{}-{}",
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

fn assert_success(output: Output) {
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn edit_preserves_scene20_and_scene21_unrelated_f64_bits() {
    for schema_version in [20, 21] {
        let root = TestRoot::new();
        let scene_path = root.path("scene.json");
        let output_path = root.path("edited-scene.json");

        // Start from the repository's validated scene fixture and admit it through the exact byte parser.
        let mut scene = rve_scene::parse_scene_bytes(include_bytes!(
            "../../../fixtures/float-impact-v1/scene-positive.json"
        ))
        .unwrap();
        scene.schema_version = schema_version;
        // This legacy Scene20 coordinate is a known one-ULP counterexample for generic JSON admission.
        let expected_x_bits = 0x4197_d783_ffff_ffff;
        scene.layers[0].transform.x = f64::from_bits(expected_x_bits);
        let layer_id = scene.layers[0].id.clone();
        let source_bytes = serde_json::to_vec(&scene).unwrap();
        let source_scene = rve_scene::parse_scene_bytes(&source_bytes).unwrap();
        assert_eq!(source_scene.schema_version, schema_version);
        assert_eq!(
            source_scene.layers[0].transform.x.to_bits(),
            expected_x_bits
        );
        fs::write(&scene_path, &source_bytes).unwrap();

        // Change only an unrelated layer color through the public CLI edit command.
        let operations_path = root.path("edit.json");
        let layer_id_json = serde_json::to_string(&layer_id).unwrap();
        let operations = format!(
            r#"{{"version":1,"operations":[{{"type":"set_layer_color","id":{layer_id_json},"color":[0.13,0.37,0.79,1.0]}}]}}"#
        );
        fs::write(&operations_path, operations).unwrap();
        let scene_arg = scene_path.to_str().unwrap();
        let operations_arg = operations_path.to_str().unwrap();
        let output_arg = output_path.to_str().unwrap();
        assert_success(run(
            &root,
            &[
                "edit",
                scene_arg,
                "--ops",
                operations_arg,
                "--output",
                output_arg,
            ],
        ));

        // Parse the CLI output as a typed scene so its exact f64 value is never routed through Value.
        let edited = rve_scene::parse_scene_bytes(&fs::read(&output_path).unwrap()).unwrap();
        assert_eq!(edited.schema_version, schema_version);
        assert_eq!(edited.layers[0].transform.x.to_bits(), expected_x_bits);
        assert_eq!(
            edited.layers[0].color.map(f32::to_bits),
            [
                0.13_f32.to_bits(),
                0.37_f32.to_bits(),
                0.79_f32.to_bits(),
                1.0_f32.to_bits(),
            ]
        );
        assert_eq!(fs::read(&scene_path).unwrap(), source_bytes);
    }
}
