//! Verify managed editing after an actual CLI archive and restore.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use rve_project::style::{
    RecipeBuild, RecipeDefinition, RecipeRequest, RecipeSourceEnvelope, RecipeSourceStore,
    compile_managed_scene,
};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "managed-workflow-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&path).unwrap();
        if std::env::var_os("RVE_KEEP_MANAGED_WORKFLOW").is_some() {
            // An opt-in evidence run can retain the exact CLI inputs and outputs.
            eprintln!("retained workflow: {}", path.display());
        }
        Self(path)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if std::env::var_os("RVE_KEEP_MANAGED_WORKFLOW").is_none() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

fn cli(args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "command {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn recipe() -> RecipeBuild {
    RecipeBuild {
        definition: serde_json::from_slice::<RecipeDefinition>(include_bytes!(
            "../../../presets/recipes/held-ink-v1.json"
        ))
        .unwrap(),
        request: serde_json::from_slice::<RecipeRequest>(include_bytes!(
            "../../../examples/held-ink-recipes/harbor.request.json"
        ))
        .unwrap(),
        timing: None,
        liquid_timing: None,
        liquid_timing_v2: None,
        boil: None,
    }
}

fn path(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn preview(scene: &Path, output: &Path) {
    cli(&[
        "preview",
        path(scene),
        "--frame",
        "90",
        "--no-cache",
        "--output",
        path(output),
    ]);
}

fn package_restore(root: &Path, scene: &Path) -> PathBuf {
    let archive = root.join("project.rvepack");
    let restore = root.join("restored");
    let created = cli(&[
        "project",
        "package-declared",
        path(scene),
        "--output",
        path(&archive),
        "--max-bytes",
        "5000000",
        "--include-managed",
        "--max-managed-bytes",
        "1000000",
    ]);
    assert_eq!(created["format"], "RVEDECL3");
    let report = cli(&[
        "project",
        "restore-declared",
        path(&archive),
        "--output",
        path(&restore),
        "--max-bytes",
        "5000000",
    ]);
    assert_eq!(report["format"], "RVEDECL3");
    restore.join("scene.json")
}

fn exercise(whole: bool) {
    let fixture = Fixture::new();
    let source_root = fixture.0.join("source");
    let scene_path = source_root.join("scene.json");
    let recipe = recipe();
    let recipe_path = fixture.0.join("recipe.json");
    fs::write(&recipe_path, serde_json::to_vec(&recipe).unwrap()).unwrap();
    if whole {
        // Whole-scene CLI supports editing but does not create managed ownership.
        fs::create_dir_all(source_root.join("assets/fonts")).unwrap();
        fs::write(
            source_root.join("assets/fonts/NotoSans-Regular.ttf"),
            include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
        )
        .unwrap();
        let envelope = RecipeSourceEnvelope::compiler1(recipe.clone());
        let hash = RecipeSourceStore::new(&source_root)
            .unwrap()
            .store_envelope(&envelope)
            .unwrap();
        let scene = compile_managed_scene(&envelope, &hash).unwrap();
        fs::write(&scene_path, serde_json::to_vec(&scene).unwrap()).unwrap();
    } else {
        cli(&["project", "new", path(&source_root)]);
        let mut host: Value = serde_json::from_slice(&fs::read(&scene_path).unwrap()).unwrap();
        host["schema_version"] = json!(21);
        host["width"] = json!(640);
        host["height"] = json!(360);
        host["fps"] = json!({"numerator":30,"denominator":1});
        host["duration_frames"] = json!(300);
        host["layers"] = json!([{"id":"manual","content":{"type":"text","text":"HOST","font":"sans","size":18,"max_width":120},"color":[1,1,1,1]}]);
        fs::write(&scene_path, serde_json::to_vec(&host).unwrap()).unwrap();
        let hash = rve_project::Project::open(&scene_path)
            .unwrap()
            .content_hash;
        cli(&[
            "styles",
            "instance",
            "attach",
            path(&scene_path),
            "--expected-hash",
            &hash,
            "--recipe",
            path(&recipe_path),
        ]);
    }
    let before = fixture.0.join("before.png");
    preview(&scene_path, &before);
    let restored = package_restore(&fixture.0, &scene_path);
    let after = fixture.0.join("restored.png");
    preview(&restored, &after);
    assert_eq!(fs::read(&before).unwrap(), fs::read(&after).unwrap());
    let hash = rve_project::Project::open(&restored).unwrap().content_hash;
    let mut edited = recipe.clone();
    edited
        .request
        .content
        .text
        .insert("title".into(), "RESTORED / UPDATED".into());
    fs::write(&recipe_path, serde_json::to_vec(&edited).unwrap()).unwrap();
    if whole {
        cli(&[
            "styles",
            "whole",
            "compose",
            path(&restored),
            "--expected-hash",
            &hash,
            "--recipe",
            path(&recipe_path),
        ]);
    } else {
        cli(&[
            "styles",
            "instance",
            "compose",
            path(&restored),
            "--expected-hash",
            &hash,
            "--instance",
            "harbor",
            "--recipe",
            path(&recipe_path),
        ]);
    }
    let changed = fixture.0.join("changed.png");
    preview(&restored, &changed);
    assert_ne!(fs::read(&after).unwrap(), fs::read(&changed).unwrap());
    let new_hash = rve_project::Project::open(&restored).unwrap().content_hash;
    if whole {
        cli(&[
            "styles",
            "whole",
            "verify",
            path(&restored),
            "--expected-hash",
            &new_hash,
        ]);
    }
    // The unedited source project remains unchanged by composing the restored copy.
    let original_again = fixture.0.join("original-again.png");
    preview(&scene_path, &original_again);
    assert_eq!(
        fs::read(&before).unwrap(),
        fs::read(&original_again).unwrap()
    );
}

#[test]
fn whole_scene_can_be_edited_after_package_restore() {
    exercise(true);
}

#[test]
fn instance_can_be_edited_after_package_restore() {
    exercise(false);
}
