//! Source-aware Scene18 instance migration through the public CLI.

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
fn migration_preserves_owned_graph_and_rejects_races_and_missing_sources() {
    // All test projects and files are owned by this test and created under KIOXIA TMPDIR.
    let root = std::env::temp_dir().join(format!(
        "rve-managed-migration-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&root).unwrap();
    let directory = root.join("project");
    let created = success(&["project", "new", directory.to_str().unwrap()]);
    let scene = PathBuf::from(created["scene"].as_str().unwrap());
    let mut host: Value = serde_json::from_slice(&fs::read(&scene).unwrap()).unwrap();
    // Exercise the source-aware path from a genuine historical host.
    host["schema_version"] = json!(18);
    // This fixture exercises the original Scene18 to Scene19 migration.
    host["schema_version"] = json!(18);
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
    let expected = attached["content_hash"].as_str().unwrap();
    let before = fs::read(&scene).unwrap();
    let original = rve_project::Project::open(&scene).unwrap();
    let output = directory.join("migrated.json");
    // Stale hash and wrong output directories are rejected before publication.
    assert!(
        !run(&[
            "migrate-managed",
            scene.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--expected-hash",
            &initial
        ])
        .status
        .success()
    );
    assert!(!output.exists());
    assert!(
        !run(&[
            "migrate-managed",
            scene.to_str().unwrap(),
            "--output",
            root.join("outside.json").to_str().unwrap(),
            "--expected-hash",
            expected
        ])
        .status
        .success()
    );
    let current_output = directory.join("current.json");
    let current = success(&[
        "migrate-managed",
        scene.to_str().unwrap(),
        "--output",
        current_output.to_str().unwrap(),
        "--expected-hash",
        expected,
    ]);
    assert_eq!(current["schema_version"], rve_scene::SCHEMA_VERSION);
    let current = rve_project::Project::open(&current_output).unwrap();
    let source = RecipeSourceStore::open_existing(&directory)
        .unwrap()
        .unwrap()
        .load_envelope(&current.scene.authoring_instances[0].storage_hash)
        .unwrap()
        .unwrap();
    rve_project::style::verify_managed_instance(
        &current.scene,
        &current.scene.authoring_instances[0].instance_id,
        &source,
        &current.scene.authoring_instances[0].storage_hash,
    )
    .unwrap();
    let response = success(&[
        "migrate-managed",
        scene.to_str().unwrap(),
        "--output",
        output.to_str().unwrap(),
        "--expected-hash",
        expected,
        "--target-version",
        "19",
    ]);
    assert_eq!(response["schema_version"], 19);
    assert_eq!(response["instances"], 1);
    assert_eq!(fs::read(&scene).unwrap(), before);
    let migrated = rve_project::Project::open(&output).unwrap();
    assert_eq!(migrated.scene.layers[0], original.scene.layers[0]);
    let receipt = &migrated.scene.authoring_instances[0];
    let source = RecipeSourceStore::open_existing(&directory)
        .unwrap()
        .unwrap()
        .load_envelope(&receipt.storage_hash)
        .unwrap()
        .unwrap();
    rve_project::style::verify_managed_instance(
        &migrated.scene,
        &receipt.instance_id,
        &source,
        &receipt.storage_hash,
    )
    .unwrap();
    // Source-verified migration also admits the new Scene21 contract without detaching ownership.
    let output21 = directory.join("managed21.json");
    let upgraded = success(&[
        "migrate-managed",
        output.to_str().unwrap(),
        "--output",
        output21.to_str().unwrap(),
        "--expected-hash",
        &migrated.content_hash,
        "--target-version",
        "21",
    ]);
    assert_eq!(upgraded["schema_version"], 21);
    let project21 = rve_project::Project::open(&output21).unwrap();
    rve_project::style::verify_managed_instance(
        &project21.scene,
        &receipt.instance_id,
        &source,
        &receipt.storage_hash,
    )
    .unwrap();
    // Existing destination is never replaced by a later attempt.
    let output_bytes = fs::read(&output).unwrap();
    assert!(
        !run(&[
            "migrate-managed",
            scene.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--expected-hash",
            expected
        ])
        .status
        .success()
    );
    assert_eq!(fs::read(&output).unwrap(), output_bytes);
    // Content-addressed source corruption is detected before any new scene appears.
    let source_path = directory
        .join(".rve/recipes")
        .join(format!("{}.json", receipt.storage_hash));
    let original_source = fs::read(&source_path).unwrap();
    fs::write(&source_path, b"{} ").unwrap();
    let corrupt = directory.join("corrupt.json");
    assert!(
        !run(&[
            "migrate-managed",
            scene.to_str().unwrap(),
            "--output",
            corrupt.to_str().unwrap(),
            "--expected-hash",
            expected
        ])
        .status
        .success()
    );
    assert!(!corrupt.exists());
    assert_eq!(fs::read(&scene).unwrap(), before);
    fs::write(&source_path, original_source).unwrap();
    // The scene remains unchanged when its immutable source store is unavailable.
    let store_dir = directory.join(".rve/recipes");
    fs::rename(&store_dir, directory.join(".rve/hidden-sources")).unwrap();
    let missing = directory.join("missing.json");
    assert!(
        !run(&[
            "migrate-managed",
            scene.to_str().unwrap(),
            "--output",
            missing.to_str().unwrap(),
            "--expected-hash",
            expected
        ])
        .status
        .success()
    );
    assert!(!missing.exists());
    assert_eq!(fs::read(&scene).unwrap(), before);
    fs::remove_dir_all(root).unwrap();
}
