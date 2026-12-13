//! Explicit whole-scene migration keeps Compiler1 ownership and source identity.

use rve_project::style::{self, RecipeBuild, RecipeSourceEnvelope, RecipeSourceStore};
use rve_render::{Backend, Renderer};
use serde_json::Value;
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
    let output = run(args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn whole_scene_upgrade_preserves_pixels_receipt_and_publication_guards() {
    // The temporary project is owned by this test and stays on the configured SSD TMPDIR.
    let root = std::env::temp_dir().join(format!(
        "rve-whole-migrate-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&root).unwrap();
    let project_dir = root.join("project");
    let created = success(&["project", "new", project_dir.to_str().unwrap()]);
    let scene_path = PathBuf::from(created["scene"].as_str().unwrap());
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let definition =
        style::parse_definition(&fs::read(repo.join("presets/recipes/held-ink-v1.json")).unwrap())
            .unwrap();
    let request = style::parse_request(
        &fs::read(repo.join("examples/held-ink-recipes/harbor.request.json")).unwrap(),
    )
    .unwrap();
    let source = RecipeSourceEnvelope::compiler1(RecipeBuild {
        definition,
        request,
        timing: None,
        liquid_timing: None,
        liquid_timing_v2: None,
        boil: None,
    });
    let store = RecipeSourceStore::new(&project_dir).unwrap();
    let storage_hash = store.store_envelope(&source).unwrap();
    let managed = style::compile_managed_scene(&source, &storage_hash).unwrap();
    fs::write(&scene_path, serde_json::to_vec_pretty(&managed).unwrap()).unwrap();
    let old_bytes = fs::read(&scene_path).unwrap();
    let old = rve_project::Project::open(&scene_path).unwrap();
    style::verify_managed_scene(&old.scene, &source, &storage_hash).unwrap();
    assert_eq!(
        success(&[
            "styles",
            "whole",
            "verify",
            scene_path.to_str().unwrap(),
            "--expected-hash",
            &old.content_hash
        ])["verified"],
        true
    );
    let output = project_dir.join("whole-v20.json");
    let bad = "0".repeat(64);
    assert!(
        !run(&[
            "migrate-managed",
            scene_path.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--expected-hash",
            &bad
        ])
        .status
        .success()
    );
    assert!(!output.exists());
    // Default migration uses the current version and retains the whole-scene receipt.
    let current_output = project_dir.join("whole-current.json");
    let current = success(&[
        "migrate-managed",
        scene_path.to_str().unwrap(),
        "--output",
        current_output.to_str().unwrap(),
        "--expected-hash",
        &old.content_hash,
    ]);
    assert_eq!(current["schema_version"], rve_scene::SCHEMA_VERSION);
    let current = rve_project::Project::open(&current_output).unwrap();
    style::verify_managed_scene(&current.scene, &source, &storage_hash).unwrap();
    assert_eq!(current.scene.authoring, old.scene.authoring);
    let result = success(&[
        "migrate-managed",
        scene_path.to_str().unwrap(),
        "--output",
        output.to_str().unwrap(),
        "--expected-hash",
        &old.content_hash,
        "--target-version",
        "20",
    ]);
    assert_eq!(result["schema_version"], 20);
    assert_eq!(result["whole_scene"], true);
    assert_eq!(fs::read(&scene_path).unwrap(), old_bytes);
    let migrated = rve_project::Project::open(&output).unwrap();
    assert_eq!(migrated.scene.authoring, old.scene.authoring);
    style::verify_managed_scene(&migrated.scene, &source, &storage_hash).unwrap();
    let mut before =
        Renderer::new_with_inputs(&old.scene, old.render_inputs.clone(), Backend::Cpu).unwrap();
    let mut after = Renderer::new_with_inputs(
        &migrated.scene,
        migrated.render_inputs.clone(),
        Backend::Cpu,
    )
    .unwrap();
    for frame in [0, 145] {
        assert_eq!(
            before.render(&old.scene, frame).unwrap().rgba,
            after.render(&migrated.scene, frame).unwrap().rgba
        );
    }
    // Exclusive publication must preserve an existing output byte for byte.
    let before_output = fs::read(&output).unwrap();
    assert!(
        !run(&[
            "migrate-managed",
            scene_path.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--expected-hash",
            &old.content_hash
        ])
        .status
        .success()
    );
    assert_eq!(fs::read(&output).unwrap(), before_output);
    // Corrupted or missing content-addressed source must not publish any scene.
    let source_path = project_dir
        .join(".rve/recipes")
        .join(format!("{storage_hash}.json"));
    let source_bytes = fs::read(&source_path).unwrap();
    fs::write(&source_path, b"{} ").unwrap();
    let corrupt = project_dir.join("corrupt.json");
    assert!(
        !run(&[
            "migrate-managed",
            scene_path.to_str().unwrap(),
            "--output",
            corrupt.to_str().unwrap(),
            "--expected-hash",
            &old.content_hash
        ])
        .status
        .success()
    );
    assert!(!corrupt.exists());
    fs::remove_file(&source_path).unwrap();
    let missing = project_dir.join("missing.json");
    assert!(
        !run(&[
            "migrate-managed",
            scene_path.to_str().unwrap(),
            "--output",
            missing.to_str().unwrap(),
            "--expected-hash",
            &old.content_hash
        ])
        .status
        .success()
    );
    assert!(!missing.exists());
    fs::write(&source_path, source_bytes).unwrap();
    assert_eq!(fs::read(&scene_path).unwrap(), old_bytes);

    // Scene21 whole-scene migration remains source-verified and preserves the original receipt.
    let output21 = project_dir.join("managed21.json");
    let upgrade = success(&[
        "migrate-managed",
        output.to_str().unwrap(),
        "--output",
        output21.to_str().unwrap(),
        "--expected-hash",
        &migrated.content_hash,
        "--target-version",
        "21",
    ]);
    assert_eq!(upgrade["schema_version"], 21);
    let upgraded = rve_project::Project::open(&output21).unwrap();
    assert_eq!(upgraded.scene.authoring, migrated.scene.authoring);
    style::verify_managed_scene(&upgraded.scene, &source, &storage_hash).unwrap();
    assert_eq!(fs::read(&output).unwrap(), before_output);

    // Scene22 retains the original Compiler1 receipt and source verification.
    let output22 = project_dir.join("managed22.json");
    let upgrade22 = success(&[
        "migrate-managed",
        output21.to_str().unwrap(),
        "--output",
        output22.to_str().unwrap(),
        "--expected-hash",
        &upgraded.content_hash,
        "--target-version",
        "22",
    ]);
    assert_eq!(upgrade22["schema_version"], 22);
    let upgraded22 = rve_project::Project::open(&output22).unwrap();
    assert_eq!(upgraded22.scene.authoring, upgraded.scene.authoring);
    style::verify_managed_scene(&upgraded22.scene, &source, &storage_hash).unwrap();
    assert_eq!(
        success(&[
            "styles",
            "whole",
            "verify",
            output22.to_str().unwrap(),
            "--expected-hash",
            &upgraded22.content_hash
        ])["verified"],
        true
    );

    // Scene23 must retain the exact source receipt and permit verified recomposition.
    let output23 = project_dir.join("managed23.json");
    let upgrade23 = success(&[
        "migrate-managed",
        output22.to_str().unwrap(),
        "--output",
        output23.to_str().unwrap(),
        "--expected-hash",
        &upgraded22.content_hash,
        "--target-version",
        "23",
    ]);
    assert_eq!(upgrade23["schema_version"], 23);
    let upgraded23 = rve_project::Project::open(&output23).unwrap();
    assert_eq!(upgraded23.scene.authoring, upgraded22.scene.authoring);
    style::verify_managed_scene(&upgraded23.scene, &source, &storage_hash).unwrap();
    assert_eq!(
        success(&[
            "styles",
            "whole",
            "verify",
            output23.to_str().unwrap(),
            "--expected-hash",
            &upgraded23.content_hash,
        ])["verified"],
        true
    );

    // Scene20 remains manageable from the CLI without widening the frozen agent protocol.
    assert_eq!(
        success(&[
            "styles",
            "whole",
            "verify",
            output.to_str().unwrap(),
            "--expected-hash",
            &migrated.content_hash
        ])["verified"],
        true
    );
    let mut next_recipe = source.recipe.clone();
    next_recipe.request.name = "Recomposed whole scene".into();
    let recipe_path = root.join("replacement.json");
    fs::write(&recipe_path, serde_json::to_vec(&next_recipe).unwrap()).unwrap();
    let changed23 = success(&[
        "styles",
        "whole",
        "compose",
        output23.to_str().unwrap(),
        "--expected-hash",
        &upgraded23.content_hash,
        "--recipe",
        recipe_path.to_str().unwrap(),
    ]);
    let recomposed23 = rve_project::Project::open(&output23).unwrap();
    assert_eq!(recomposed23.scene.schema_version, 23);
    assert_eq!(recomposed23.scene.name, "Recomposed whole scene");
    style::verify_managed_scene(
        &recomposed23.scene,
        &RecipeSourceEnvelope::compiler1(next_recipe.clone()),
        changed23["storage_hash"].as_str().unwrap(),
    )
    .unwrap();
    let changed = success(&[
        "styles",
        "whole",
        "compose",
        output.to_str().unwrap(),
        "--expected-hash",
        &migrated.content_hash,
        "--recipe",
        recipe_path.to_str().unwrap(),
    ]);
    let changed_hash = changed["content_hash"].as_str().unwrap();
    let changed_project = rve_project::Project::open(&output).unwrap();
    assert_eq!(changed_project.scene.schema_version, 20);
    assert_eq!(changed_project.scene.name, "Recomposed whole scene");
    let changed_source = RecipeSourceEnvelope::compiler1(next_recipe);
    let changed_storage = changed["storage_hash"].as_str().unwrap();
    style::verify_managed_scene(&changed_project.scene, &changed_source, changed_storage).unwrap();
    assert_eq!(
        success(&[
            "styles",
            "whole",
            "verify",
            output.to_str().unwrap(),
            "--expected-hash",
            changed_hash
        ])["verified"],
        true
    );
    assert!(
        !run(&[
            "styles",
            "whole",
            "compose",
            output.to_str().unwrap(),
            "--expected-hash",
            &migrated.content_hash,
            "--recipe",
            recipe_path.to_str().unwrap()
        ])
        .status
        .success()
    );
    // Tampering with the new immutable source must not change the scene.
    let changed_bytes = fs::read(&output).unwrap();
    let changed_source_path = project_dir
        .join(".rve/recipes")
        .join(format!("{changed_storage}.json"));
    let valid_source_bytes = fs::read(&changed_source_path).unwrap();
    fs::write(&changed_source_path, b"{} ").unwrap();
    assert!(
        !run(&[
            "styles",
            "whole",
            "verify",
            output.to_str().unwrap(),
            "--expected-hash",
            changed_hash
        ])
        .status
        .success()
    );
    assert!(
        !run(&[
            "styles",
            "whole",
            "compose",
            output.to_str().unwrap(),
            "--expected-hash",
            changed_hash,
            "--recipe",
            recipe_path.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert_eq!(fs::read(&output).unwrap(), changed_bytes);
    fs::write(&changed_source_path, valid_source_bytes).unwrap();
    let mut expected_detached = changed_project.scene.clone();
    expected_detached.authoring = None;
    fs::rename(
        project_dir.join(".rve/recipes"),
        project_dir.join(".rve/hidden-recipes"),
    )
    .unwrap();
    let detached = success(&[
        "styles",
        "whole",
        "detach",
        output.to_str().unwrap(),
        "--expected-hash",
        changed_hash,
    ]);
    assert_eq!(detached["operation"], "detach");
    let detached_project = rve_project::Project::open(&output).unwrap();
    assert_eq!(detached_project.scene, expected_detached);
    let mut rendered_before = Renderer::new_with_inputs(
        &changed_project.scene,
        changed_project.render_inputs.clone(),
        Backend::Cpu,
    )
    .unwrap();
    let mut rendered_after = Renderer::new_with_inputs(
        &detached_project.scene,
        detached_project.render_inputs.clone(),
        Backend::Cpu,
    )
    .unwrap();
    assert_eq!(
        rendered_before
            .render(&changed_project.scene, 145)
            .unwrap()
            .rgba,
        rendered_after
            .render(&detached_project.scene, 145)
            .unwrap()
            .rgba
    );
    assert_eq!(fs::read(&scene_path).unwrap(), old_bytes);
    fs::remove_dir_all(root).unwrap();
}
