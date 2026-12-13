//! Real CLI packaging restores the managed source needed for later edits.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use rve_project::style::{
    RecipeBuild, RecipeDefinition, RecipeRequest, RecipeSourceEnvelope, RecipeSourceStore,
    compile_managed_scene, verify_managed_scene,
};
use std::{fs, path::Path, process::Command};

#[test]
fn managed_package_cli_roundtrips_edit_source() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "managed-package-cli-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir_all(root.join("assets/fonts")).unwrap();
    fs::write(
        root.join("assets/fonts/NotoSans-Regular.ttf"),
        include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let source = RecipeSourceEnvelope::compiler1(RecipeBuild {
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
    });
    let hash = RecipeSourceStore::new(&root)
        .unwrap()
        .store_envelope(&source)
        .unwrap();
    let scene = compile_managed_scene(&source, &hash).unwrap();
    let scene_path = root.join("scene.json");
    fs::write(&scene_path, serde_json::to_vec(&scene).unwrap()).unwrap();
    let package = root.join("managed.rvepack");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["project", "package-declared"])
        .arg(&scene_path)
        .arg("--output")
        .arg(&package)
        .args([
            "--max-bytes",
            "5000000",
            "--include-managed",
            "--max-managed-bytes",
            "1000000",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["format"], "RVEDECL3");
    let restored = root.join("restored");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["project", "restore-declared"])
        .arg(&package)
        .arg("--output")
        .arg(&restored)
        .args(["--max-bytes", "5000000"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["format"], "RVEDECL3");
    let project = rve_project::Project::open(&restored.join("scene.json")).unwrap();
    let decoded = RecipeSourceStore::open_existing(&restored)
        .unwrap()
        .unwrap()
        .load_envelope(&hash)
        .unwrap()
        .unwrap();
    // A restored receipt must still authorize its original typed editable source.
    verify_managed_scene(&project.scene, &decoded, &hash).unwrap();
    assert_eq!(source, decoded);
    drop(project);
    fs::remove_dir_all(root).unwrap();
}
