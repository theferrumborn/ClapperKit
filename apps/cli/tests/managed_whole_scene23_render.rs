//! Real CLI Scene23 publication retains CPU pixels and rejects a tampered source.
use rve_project::style::{self, RecipeBuild, RecipeSourceEnvelope, RecipeSourceStore};
use rve_render::{Backend, Renderer};
use std::{fs, path::Path, process::Command};

#[test]
fn cli_scene23_migration_preserves_rendered_output_and_rejects_changed_source() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = repo
        .join(".tmp")
        .join(format!("cli-scene23-render-{}-{nonce}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let source = RecipeSourceEnvelope::compiler1(RecipeBuild {
        definition: style::parse_definition(
            &fs::read(repo.join("presets/recipes/held-ink-v1.json")).unwrap(),
        )
        .unwrap(),
        request: style::parse_request(
            &fs::read(repo.join("examples/held-ink-recipes/harbor.request.json")).unwrap(),
        )
        .unwrap(),
        timing: None,
        liquid_timing: None,
        liquid_timing_v2: None,
        boil: None,
    });
    let store = RecipeSourceStore::new(&root).unwrap();
    let storage_hash = store.store_envelope(&source).unwrap();
    let original = style::compile_managed_scene(&source, &storage_hash).unwrap();
    let scene_path = root.join("scene.json");
    let original_bytes = serde_json::to_vec(&original).unwrap();
    fs::write(&scene_path, &original_bytes).unwrap();
    // The CLI admission snapshots the scene's font from the same project root.
    let font_path = root.join("assets/fonts/NotoSans-Regular.ttf");
    fs::create_dir_all(font_path.parent().unwrap()).unwrap();
    fs::copy(repo.join("assets/fonts/NotoSans-Regular.ttf"), &font_path).unwrap();
    let before = rve_project::Project::open(&scene_path).unwrap();
    let output = root.join("scene23.json");
    let migrate = |destination: &Path| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("migrate-managed")
            .arg(&scene_path)
            .arg("--output")
            .arg(destination)
            .arg("--expected-hash")
            .arg(&before.content_hash)
            .arg("--target-version")
            .arg("23")
            .output()
            .unwrap()
    };
    let result = migrate(&output);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let after = rve_project::Project::open(&output).unwrap();
    assert_eq!(after.scene.schema_version, 23);
    style::verify_managed_scene(&after.scene, &source, &storage_hash).unwrap();
    let mut old_renderer =
        Renderer::new_with_inputs(&before.scene, before.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let mut new_renderer =
        Renderer::new_with_inputs(&after.scene, after.render_inputs.clone(), Backend::Cpu).unwrap();
    let mut frames = Vec::new();
    for frame in [0, 145] {
        let expected = old_renderer.render(&before.scene, frame).unwrap().rgba;
        let actual = new_renderer.render(&after.scene, frame).unwrap().rgba;
        assert_eq!(actual, expected, "CLI migration changed frame {frame}");
        frames.push(actual);
    }
    assert_ne!(frames[0], frames[1], "fixture must contain actual motion");
    // A changed content-addressed source must never publish another scene.
    let source_path = root
        .join(".rve/recipes")
        .join(format!("{storage_hash}.json"));
    fs::write(&source_path, b"{} ").unwrap();
    let rejected = root.join("tampered.json");
    assert!(!migrate(&rejected).status.success());
    assert!(!rejected.exists());
    assert_eq!(fs::read(&scene_path).unwrap(), original_bytes);
    fs::remove_dir_all(root).unwrap();
}
