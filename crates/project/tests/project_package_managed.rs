//! Managed source capture and restore retain verified edit authority.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use rve_project::{
    project_package::{capture_managed_inputs, restore_declared_inputs, verify_declared_inputs},
    style::{
        RecipeBuild, RecipeDefinition, RecipeRequest, RecipeSourceEnvelope, RecipeSourceStore,
        compile_managed_scene, verify_managed_scene,
    },
};
use rve_scene::ResourceLimits;
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, path::PathBuf};

static NEXT: AtomicU64 = AtomicU64::new(0);

fn setup() -> (PathBuf, RecipeSourceEnvelope, String) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "managed-package-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
    fs::create_dir_all(root.join("assets/fonts")).unwrap();
    fs::write(
        root.join("assets/fonts/NotoSans-Regular.ttf"),
        include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let definition: RecipeDefinition =
        serde_json::from_slice(include_bytes!("../../../presets/recipes/held-ink-v1.json"))
            .unwrap();
    let request: RecipeRequest = serde_json::from_slice(include_bytes!(
        "../../../examples/held-ink-recipes/harbor.request.json"
    ))
    .unwrap();
    let source = RecipeSourceEnvelope::compiler1(RecipeBuild {
        definition,
        request,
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
    fs::write(root.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
    (root, source, hash)
}

#[test]
fn managed_source_roundtrip_preserves_edit_verification() {
    let (root, source, hash) = setup();
    let scene = root.join("scene.json");
    let archive = root.join("managed.rvepack");
    let limits = ResourceLimits::default();
    capture_managed_inputs(
        &scene,
        &archive,
        &limits,
        5_000_000,
        &[],
        0,
        1_000_000,
        || false,
    )
    .unwrap();
    let report = verify_declared_inputs(&archive, &limits, 5_000_000, || false).unwrap();
    assert_eq!(report.format, "RVEDECL3");
    // Corrupted recipe bytes must fail before any destination is published.
    let mut damaged = fs::read(&archive).unwrap();
    let manifest_len = u64::from_le_bytes(damaged[8..16].try_into().unwrap()) as usize;
    let manifest: serde_json::Value =
        serde_json::from_slice(&damaged[16..16 + manifest_len]).unwrap();
    let mut offset = 16 + manifest_len + manifest["scene_bytes"].as_u64().unwrap() as usize;
    for entry in manifest["inputs"].as_array().unwrap() {
        let length = entry["bytes"].as_u64().unwrap() as usize;
        if entry["role"] == "recipe" {
            damaged[offset] ^= 1;
            break;
        }
        offset += length;
    }
    let corrupt_path = root.join("corrupt.rvepack");
    fs::write(&corrupt_path, damaged).unwrap();
    assert!(verify_declared_inputs(&corrupt_path, &limits, 5_000_000, || false).is_err());
    assert!(
        restore_declared_inputs(
            &corrupt_path,
            &root.join("corrupt-out"),
            &limits,
            5_000_000,
            || false
        )
        .is_err()
    );
    assert!(!root.join("corrupt-out").exists());
    let restored = root.join("restored");
    restore_declared_inputs(&archive, &restored, &limits, 5_000_000, || false).unwrap();
    let restored_scene = rve_project::Project::open(&restored.join("scene.json")).unwrap();
    let restored_source = RecipeSourceStore::open_existing(&restored)
        .unwrap()
        .unwrap()
        .load_envelope(&hash)
        .unwrap()
        .unwrap();
    assert_eq!(restored_source, source);
    verify_managed_scene(&restored_scene.scene, &restored_source, &hash).unwrap();
    drop(restored_scene);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn managed_source_missing_budget_and_tampering_fail_closed() {
    let (root, _, hash) = setup();
    let scene = root.join("scene.json");
    let archive = root.join("managed.rvepack");
    let limits = ResourceLimits::default();
    let error = capture_managed_inputs(&scene, &archive, &limits, 5_000_000, &[], 0, 1, || false)
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("recipe source exceeds read budget")
    );
    assert!(!archive.exists());
    fs::write(root.join(format!(".rve/recipes/{hash}.json")), b"{}").unwrap();
    assert!(
        capture_managed_inputs(
            &scene,
            &archive,
            &limits,
            5_000_000,
            &[],
            0,
            1_000_000,
            || false
        )
        .is_err()
    );
    assert!(!archive.exists());
    fs::remove_file(root.join(format!(".rve/recipes/{hash}.json"))).unwrap();
    assert!(
        capture_managed_inputs(
            &scene,
            &archive,
            &limits,
            5_000_000,
            &[],
            0,
            1_000_000,
            || false
        )
        .is_err()
    );
    assert!(!archive.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn forged_recipe_manifest_and_version_downgrade_are_rejected() {
    let (root, _, _) = setup();
    let archive = root.join("managed.rvepack");
    let limits = ResourceLimits::default();
    capture_managed_inputs(
        &root.join("scene.json"),
        &archive,
        &limits,
        5_000_000,
        &[],
        0,
        1_000_000,
        || false,
    )
    .unwrap();
    let bytes = fs::read(&archive).unwrap();
    let length = u64::from_le_bytes(bytes[8..16].try_into().unwrap()) as usize;
    let manifest: serde_json::Value = serde_json::from_slice(&bytes[16..16 + length]).unwrap();
    let payload = &bytes[16 + length..];
    let check = |name: &str, value: &serde_json::Value, magic: &[u8; 8], body: &[u8]| {
        let data = serde_json::to_vec(value).unwrap();
        let mut forged = Vec::new();
        forged.extend_from_slice(magic);
        forged.extend_from_slice(&(data.len() as u64).to_le_bytes());
        forged.extend_from_slice(&data);
        forged.extend_from_slice(body);
        let path = root.join(name);
        fs::write(&path, forged).unwrap();
        assert!(verify_declared_inputs(&path, &limits, 5_000_000, || false).is_err());
        let out = root.join(format!("out-{name}"));
        assert!(restore_declared_inputs(&path, &out, &limits, 5_000_000, || false).is_err());
        assert!(!out.exists());
    };
    let mut forged = manifest.clone();
    let entries = forged["inputs"].as_array_mut().unwrap();
    let recipe = entries
        .iter_mut()
        .find(|entry| entry["role"] == "recipe")
        .unwrap();
    recipe["path"] = serde_json::json!(".rve/recipes/other.json");
    check("path.rvepack", &forged, b"RVEDECL3", payload);
    let mut missing = manifest.clone();
    missing["inputs"]
        .as_array_mut()
        .unwrap()
        .retain(|entry| entry["role"] != "recipe");
    let recipe_bytes = manifest["inputs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["role"] == "recipe")
        .unwrap()["bytes"]
        .as_u64()
        .unwrap() as usize;
    // Recipe is the final payload in this fixture, so remove its bytes with its entry.
    assert_eq!(
        manifest["inputs"].as_array().unwrap().last().unwrap()["role"],
        "recipe"
    );
    check(
        "missing.rvepack",
        &missing,
        b"RVEDECL3",
        &payload[..payload.len() - recipe_bytes],
    );
    let mut duplicate = manifest.clone();
    let entries = duplicate["inputs"].as_array_mut().unwrap();
    let recipe = entries
        .iter()
        .find(|entry| entry["role"] == "recipe")
        .unwrap()
        .clone();
    entries.push(recipe);
    let mut duplicated_payload = payload.to_vec();
    duplicated_payload.extend_from_slice(&payload[payload.len() - recipe_bytes..]);
    check(
        "duplicate.rvepack",
        &duplicate,
        b"RVEDECL3",
        &duplicated_payload,
    );
    check("downgrade.rvepack", &manifest, b"RVEDECL2", payload);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn managed_instance_roundtrip_reopens_its_source_and_ownership() {
    let (root, source, hash) = setup();
    let mut second = source.clone();
    second.recipe.request.instance_id = "second-instance".into();
    let second_hash = RecipeSourceStore::new(&root)
        .unwrap()
        .store_envelope(&second)
        .unwrap();
    let mut host = compile_managed_scene(&source, &hash).unwrap();
    host.authoring = None;
    host.layers.clear();
    host.compositions.clear();
    host.schema_version = 22;
    let host = rve_project::style::attach_managed_instance(&host, &source, &hash).unwrap();
    let host = rve_project::style::attach_managed_instance(&host, &second, &second_hash).unwrap();
    fs::write(root.join("scene.json"), serde_json::to_vec(&host).unwrap()).unwrap();
    let limits = ResourceLimits::default();
    let archive = root.join("instance.rvepack");
    capture_managed_inputs(
        &root.join("scene.json"),
        &archive,
        &limits,
        5_000_000,
        &[],
        0,
        1_000_000,
        || false,
    )
    .unwrap();
    let destination = root.join("instance-restored");
    restore_declared_inputs(&archive, &destination, &limits, 5_000_000, || false).unwrap();
    let scene = rve_project::Project::open(&destination.join("scene.json")).unwrap();
    let input = RecipeSourceStore::open_existing(&destination)
        .unwrap()
        .unwrap()
        .load_envelope(&hash)
        .unwrap()
        .unwrap();
    rve_project::style::verify_managed_instance(
        &scene.scene,
        &host.authoring_instances[0].instance_id,
        &input,
        &hash,
    )
    .unwrap();
    let second_input = RecipeSourceStore::open_existing(&destination)
        .unwrap()
        .unwrap()
        .load_envelope(&second_hash)
        .unwrap()
        .unwrap();
    rve_project::style::verify_managed_instance(
        &scene.scene,
        "second-instance",
        &second_input,
        &second_hash,
    )
    .unwrap();
    drop(scene);
    fs::remove_dir_all(root).unwrap();
}
