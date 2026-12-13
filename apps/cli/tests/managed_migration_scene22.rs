//! Source-aware Scene22 instance migration through the public CLI.

use rve_project::style::{RecipeBuild, RecipeDefinition, RecipeRequest, RecipeSourceStore};
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap()
}

fn success(args: &[&str]) -> Value {
    let result = run(args);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(&result.stdout).unwrap()
}

#[test]
fn scene21_instance_migrates_to_scene22_with_owned_source_intact() {
    // All fixture files use the test runner's KIOXIA-backed TMPDIR.
    let root = std::env::temp_dir().join(format!(
        "rve-managed-scene22-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&root).unwrap();
    let directory = root.join("project");
    let created = success(&["project", "new", directory.to_str().unwrap()]);
    let scene = PathBuf::from(created["scene"].as_str().unwrap());
    let mut host: Value = serde_json::from_slice(&fs::read(&scene).unwrap()).unwrap();
    host["schema_version"] = json!(21);
    host["width"] = json!(640);
    host["height"] = json!(360);
    host["fps"] = json!({"numerator":30,"denominator":1});
    host["duration_frames"] = json!(300);
    host["layers"] = json!([{"id":"manual","content":{"type":"text","text":"HOST","font":"sans","size":18,"max_width":120},"color":[1,1,1,1]}]);
    fs::write(&scene, serde_json::to_vec_pretty(&host).unwrap()).unwrap();

    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let definition: RecipeDefinition =
        serde_json::from_slice(&fs::read(repo.join("presets/recipes/held-ink-v1.json")).unwrap())
            .unwrap();
    let request: RecipeRequest = serde_json::from_slice(
        &fs::read(repo.join("examples/held-ink-recipes/harbor.request.json")).unwrap(),
    )
    .unwrap();
    let recipe = root.join("recipe.json");
    fs::write(
        &recipe,
        serde_json::to_vec(&RecipeBuild {
            definition,
            request,
            timing: None,
            liquid_timing: None,
            liquid_timing_v2: None,
            boil: None,
        })
        .unwrap(),
    )
    .unwrap();

    let initial = rve_project::Project::open(&scene).unwrap().content_hash;
    let attached = success(&[
        "styles",
        "instance",
        "attach",
        scene.to_str().unwrap(),
        "--expected-hash",
        &initial,
        "--recipe",
        recipe.to_str().unwrap(),
    ]);
    let attached_hash = attached["content_hash"].as_str().unwrap().to_owned();
    let original_scene_bytes = fs::read(&scene).unwrap();
    let attached_project = rve_project::Project::open(&scene).unwrap();
    let original_manual_layer = attached_project.scene.layers[0].clone();
    let receipt = attached_project.scene.authoring_instances[0].clone();
    let store = RecipeSourceStore::open_existing(&directory)
        .unwrap()
        .unwrap();
    let source_bytes = fs::read(
        directory
            .join(".rve/recipes")
            .join(format!("{}.json", receipt.storage_hash)),
    )
    .unwrap();
    let source = store.load_envelope(&receipt.storage_hash).unwrap().unwrap();
    let output = directory.join("scene22.json");

    // A stale source hash is rejected and publishes no destination.
    let stale = run(&[
        "migrate-managed",
        scene.to_str().unwrap(),
        "--output",
        output.to_str().unwrap(),
        "--expected-hash",
        &initial,
        "--target-version",
        "22",
    ]);
    assert!(!stale.status.success());
    assert!(!output.exists());

    let response = success(&[
        "migrate-managed",
        scene.to_str().unwrap(),
        "--output",
        output.to_str().unwrap(),
        "--expected-hash",
        &attached_hash,
        "--target-version",
        "22",
    ]);
    assert_eq!(response["schema_version"], 22);
    assert_eq!(response["instances"], 1);
    assert_eq!(fs::read(&scene).unwrap(), original_scene_bytes);
    assert_eq!(
        fs::read(
            directory
                .join(".rve/recipes")
                .join(format!("{}.json", receipt.storage_hash))
        )
        .unwrap(),
        source_bytes
    );

    let migrated = rve_project::Project::open(&output).unwrap();
    assert_eq!(migrated.scene.schema_version, 22);
    assert_eq!(migrated.scene.layers[0], original_manual_layer);
    let migrated_receipt = &migrated.scene.authoring_instances[0];
    assert_eq!(migrated_receipt.instance_id, receipt.instance_id);
    assert_eq!(migrated_receipt.storage_hash, receipt.storage_hash);
    rve_project::style::verify_managed_instance(
        &migrated.scene,
        &migrated_receipt.instance_id,
        &source,
        &migrated_receipt.storage_hash,
    )
    .unwrap();

    // Exercise the Scene23 CLI transition using the newly inspected identity.
    let output23 = directory.join("scene23.json");
    let response23 = success(&[
        "migrate-managed",
        output.to_str().unwrap(),
        "--output",
        output23.to_str().unwrap(),
        "--expected-hash",
        &migrated.content_hash,
        "--target-version",
        "23",
    ]);
    assert_eq!(response23["schema_version"], 23);
    let next = rve_project::Project::open(&output23).unwrap();
    assert_eq!(next.scene.layers[0], original_manual_layer);
    assert_eq!(
        next.scene.authoring_instances,
        migrated.scene.authoring_instances
    );
    rve_project::style::verify_managed_instance(
        &next.scene,
        &receipt.instance_id,
        &source,
        &receipt.storage_hash,
    )
    .unwrap();

    let mut replacement: RecipeBuild = serde_json::from_slice(&fs::read(&recipe).unwrap()).unwrap();
    replacement
        .request
        .content
        .text
        .insert("title".into(), "SCENE23 REVISED".into());
    fs::write(&recipe, serde_json::to_vec(&replacement).unwrap()).unwrap();
    let composed = success(&[
        "styles",
        "instance",
        "compose",
        output23.to_str().unwrap(),
        "--expected-hash",
        &next.content_hash,
        "--instance",
        &receipt.instance_id,
        "--recipe",
        recipe.to_str().unwrap(),
    ]);
    let changed = rve_project::Project::open(&output23).unwrap();
    assert_eq!(changed.scene.schema_version, 23);
    assert_eq!(changed.scene.layers[0], original_manual_layer);
    assert_ne!(
        changed.scene.authoring_instances,
        next.scene.authoring_instances
    );
    let current_receipt = &changed.scene.authoring_instances[0];
    let current_source = store
        .load_envelope(&current_receipt.storage_hash)
        .unwrap()
        .unwrap();
    rve_project::style::verify_managed_instance(
        &changed.scene,
        &current_receipt.instance_id,
        &current_source,
        &current_receipt.storage_hash,
    )
    .unwrap();
    // A corrupted content-addressed source must reject composition without altering the scene.
    let before_tamper = fs::read(&output23).unwrap();
    let source_path = directory
        .join(".rve/recipes")
        .join(format!("{}.json", current_receipt.storage_hash));
    let current_source_bytes = fs::read(&source_path).unwrap();
    fs::write(&source_path, b"{}\n").unwrap();
    let rejected = run(&[
        "styles",
        "instance",
        "compose",
        output23.to_str().unwrap(),
        "--expected-hash",
        composed["content_hash"].as_str().unwrap(),
        "--instance",
        &receipt.instance_id,
        "--recipe",
        recipe.to_str().unwrap(),
    ]);
    assert!(!rejected.status.success());
    assert_eq!(fs::read(&output23).unwrap(), before_tamper);

    // Scene23 attach and theme must also reject corruption of an unrelated receipt.
    fs::write(&source_path, current_source_bytes).unwrap();
    replacement.request.instance_id = "island".into();
    let second_recipe = root.join("second-recipe.json");
    fs::write(&second_recipe, serde_json::to_vec(&replacement).unwrap()).unwrap();
    let second = success(&[
        "styles",
        "instance",
        "attach",
        output23.to_str().unwrap(),
        "--expected-hash",
        composed["content_hash"].as_str().unwrap(),
        "--recipe",
        second_recipe.to_str().unwrap(),
    ]);
    let attached23 = rve_project::Project::open(&output23).unwrap();
    assert_eq!(attached23.scene.authoring_instances.len(), 2);
    let tokens = root.join("tokens.json");
    fs::write(&tokens, br#"{"accent":[0.05,0.2,0.9,1.0]}"#).unwrap();
    let themed = success(&[
        "styles",
        "theme",
        output23.to_str().unwrap(),
        "--instance",
        &receipt.instance_id,
        "--expected-hash",
        second["content_hash"].as_str().unwrap(),
        "--tokens",
        tokens.to_str().unwrap(),
    ]);
    let scene_before_rejection = fs::read(&output23).unwrap();
    let themed_project = rve_project::Project::open(&output23).unwrap();
    let other = themed_project
        .scene
        .authoring_instances
        .iter()
        .find(|item| item.instance_id == "island")
        .unwrap();
    let other_path = directory
        .join(".rve/recipes")
        .join(format!("{}.json", other.storage_hash));
    fs::write(other_path, b"{}\n").unwrap();
    let bad_theme = run(&[
        "styles",
        "theme",
        output23.to_str().unwrap(),
        "--instance",
        &receipt.instance_id,
        "--expected-hash",
        themed["content_hash"].as_str().unwrap(),
        "--tokens",
        tokens.to_str().unwrap(),
    ]);
    assert!(!bad_theme.status.success());
    assert_eq!(fs::read(&output23).unwrap(), scene_before_rejection);
    replacement.request.instance_id = "third".into();
    let third_recipe = root.join("third-recipe.json");
    fs::write(&third_recipe, serde_json::to_vec(&replacement).unwrap()).unwrap();
    let bad_attach = run(&[
        "styles",
        "instance",
        "attach",
        output23.to_str().unwrap(),
        "--expected-hash",
        themed["content_hash"].as_str().unwrap(),
        "--recipe",
        third_recipe.to_str().unwrap(),
    ]);
    assert!(!bad_attach.status.success());
    assert_eq!(fs::read(&output23).unwrap(), scene_before_rejection);

    fs::remove_dir_all(root).unwrap();
}
