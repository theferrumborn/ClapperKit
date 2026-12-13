use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

static ID: AtomicU64 = AtomicU64::new(0);

fn invoke(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap()
}

fn rve(args: &[&str]) -> Value {
    let output = invoke(args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn scene19_cli_imports_disjoint_font_scopes_and_preserves_managed_lifecycle() {
    use rve_project::style::{RecipeBuild, RecipeDefinition, RecipeRequest};
    // The SSD wrapper controls TMPDIR for all subprocess outputs and project assets.
    let root = std::env::temp_dir().join(format!(
        "rve-scoped-cli-{}-{}",
        std::process::id(),
        ID.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&root).unwrap();
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let project = root.join("project");
    let created = rve(&["project", "new", project.to_str().unwrap()]);
    let original = PathBuf::from(created["scene"].as_str().unwrap());
    let mut host: Value = serde_json::from_slice(&fs::read(&original).unwrap()).unwrap();
    // This fixture exercises the original Scene18 to Scene19 migration.
    host["schema_version"] = json!(18);
    host["width"] = json!(640);
    host["height"] = json!(360);
    host["fps"] = json!({"numerator":30,"denominator":1});
    host["duration_frames"] = json!(300);
    host["layers"] = json!([{"id":"manual","content":{"type":"text","text":"HOST","font":"sans","size":18,"max_width":120},"color":[1,1,1,1]}]);
    fs::write(&original, serde_json::to_vec_pretty(&host).unwrap()).unwrap();
    let scene = project.join("scene19.json");
    assert_eq!(
        rve(&[
            "migrate",
            original.to_str().unwrap(),
            "--output",
            scene.to_str().unwrap(),
            "--target-version",
            "19"
        ])["schema_version"],
        19
    );
    let definition: RecipeDefinition =
        serde_json::from_slice(&fs::read(repo.join("presets/recipes/held-ink-v1.json")).unwrap())
            .unwrap();
    let mut request: RecipeRequest = serde_json::from_slice(
        &fs::read(repo.join("examples/held-ink-recipes/harbor.request.json")).unwrap(),
    )
    .unwrap();
    // Keep the same source ID with a different descriptor to exercise namespacing collisions.
    fs::copy(
        repo.join("assets/fonts/NotoSans-Regular.ttf"),
        project.join("assets/fonts/source-sans.ttf"),
    )
    .unwrap();
    fs::copy(
        repo.join("assets/fonts/NotoSansHebrew-Regular.ttf"),
        project.join("assets/fonts/hebrew.ttf"),
    )
    .unwrap();
    fs::copy(
        repo.join("assets/fonts/NotoNaskhArabic-Regular.ttf"),
        project.join("assets/fonts/arabic.ttf"),
    )
    .unwrap();
    request.fonts[0].path = "assets/fonts/source-sans.ttf".into();
    request.fonts.push(rve_scene::FontAsset {
        id: "fallback".into(),
        path: "assets/fonts/hebrew.ttf".into(),
        family: "Noto Sans Hebrew".into(),
    });
    request
        .content
        .text
        .insert("title".into(), "שלום HELLO".into());
    let mut build = RecipeBuild {
        definition,
        request,
        timing: None,
        liquid_timing: None,
        liquid_timing_v2: None,
        boil: None,
    };
    let recipe = root.join("recipe.json");
    fs::write(&recipe, serde_json::to_vec(&build).unwrap()).unwrap();
    let before = rve_project::Project::open(&scene).unwrap();
    let initial_hash = before.content_hash.clone();
    let attached = rve(&[
        "styles",
        "instance",
        "attach",
        scene.to_str().unwrap(),
        "--expected-hash",
        &initial_hash,
        "--recipe",
        recipe.to_str().unwrap(),
    ]);
    let attached_hash = attached["content_hash"].as_str().unwrap();
    let after = rve_project::Project::open(&scene).unwrap();
    assert_eq!(after.scene.font_scope, Some(vec!["sans".into()]));
    assert_eq!(after.scene.layers[0], before.scene.layers[0]);
    assert_eq!(after.scene.fonts[0], before.scene.fonts[0]);
    let instance = &after.scene.authoring_instances[0];
    assert_eq!(instance.instance_id, "harbor");
    assert!(
        after
            .scene
            .compositions
            .iter()
            .filter(|item| instance.composition_ids.contains(&item.id))
            .all(|item| item
                .font_scope
                .as_ref()
                .is_some_and(|scope| !scope.iter().any(|id| id == "sans" || id == "fallback")))
    );
    // Optimistic concurrency rejects an old hash without changing the scene bytes.
    let attached_bytes = fs::read(&scene).unwrap();
    assert!(
        !invoke(&[
            "styles",
            "instance",
            "compose",
            scene.to_str().unwrap(),
            "--expected-hash",
            &initial_hash,
            "--instance",
            "harbor",
            "--recipe",
            recipe.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert_eq!(fs::read(&scene).unwrap(), attached_bytes);
    build.request.fonts[1].path = "assets/fonts/arabic.ttf".into();
    build.request.fonts[1].family = "Noto Naskh Arabic".into();
    build
        .request
        .content
        .text
        .insert("title".into(), "العربية".into());
    fs::write(&recipe, serde_json::to_vec(&build).unwrap()).unwrap();
    let composed = rve(&[
        "styles",
        "instance",
        "compose",
        scene.to_str().unwrap(),
        "--expected-hash",
        attached_hash,
        "--instance",
        "harbor",
        "--recipe",
        recipe.to_str().unwrap(),
    ]);
    let changed = rve_project::Project::open(&scene).unwrap();
    assert_eq!(changed.scene.layers[0], before.scene.layers[0]);
    let preview = root.join("preview.png");
    rve(&[
        "preview",
        scene.to_str().unwrap(),
        "--frame",
        "145",
        "--output",
        preview.to_str().unwrap(),
    ]);
    assert_eq!(&fs::read(preview).unwrap()[..8], b"\x89PNG\r\n\x1a\n");
    // Detaching still works after the recipe source has been removed.
    let receipt = &changed.scene.authoring_instances[0];
    fs::remove_file(
        project
            .join(".rve/recipes")
            .join(format!("{}.json", receipt.storage_hash)),
    )
    .unwrap();
    rve(&[
        "styles",
        "instance",
        "detach",
        scene.to_str().unwrap(),
        "--expected-hash",
        composed["content_hash"].as_str().unwrap(),
        "--instance",
        "harbor",
    ]);
    let detached = rve_project::Project::open(&scene).unwrap();
    assert!(detached.scene.authoring_instances.is_empty());
    assert_eq!(detached.scene.layers, changed.scene.layers);
    assert_eq!(detached.scene.compositions, changed.scene.compositions);
    assert_eq!(detached.scene.fonts, changed.scene.fonts);
    fs::remove_dir_all(root).unwrap();
}
