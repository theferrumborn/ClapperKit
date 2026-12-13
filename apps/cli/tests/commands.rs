use serde_json::Value;
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};
static ID: AtomicU64 = AtomicU64::new(0);

#[path = "../../../fixtures/support/brush_contract.rs"]
mod brush_contract;

#[path = "../../../fixtures/support/glyph_contract.rs"]
mod glyph_contract;

fn root() -> PathBuf {
    // The SSD environment sets TMPDIR, keeping integration artifacts on KIOXIA as well.
    let root = std::env::temp_dir().join(format!(
        "rve-cli-test-{}-{}",
        std::process::id(),
        ID.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&root).unwrap();
    root
}
fn rve(args: &[&str]) -> Value {
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(&result.stdout).unwrap()
}

#[cfg(unix)]
#[test]
fn theme_instance_preserves_other_content_and_rejects_stale_or_unknown_tokens() {
    use rve_project::style::{
        RecipeBuild, RecipeDefinition, RecipeRequest, RecipeSourceEnvelope, RecipeSourceStore,
        attach_managed_instance, compile_managed_scene,
    };
    let root = root();
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/held-ink-recipes");
    fs::create_dir_all(root.join("assets/fonts")).unwrap();
    fs::copy(
        fixture.join("assets/fonts/NotoSans-Regular.ttf"),
        root.join("assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let definition: RecipeDefinition = serde_json::from_slice(
        &fs::read(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../presets/recipes/held-ink-v1.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let request: RecipeRequest =
        serde_json::from_slice(&fs::read(fixture.join("harbor.request.json")).unwrap()).unwrap();
    let build = |instance: &str| {
        let mut request = request.clone();
        request.instance_id = instance.into();
        RecipeSourceEnvelope::compiler1(RecipeBuild {
            definition: definition.clone(),
            request,
            timing: None,
            liquid_timing: None,
            liquid_timing_v2: None,
            boil: None,
        })
    };
    let first = build("harbor");
    let second = build("island");
    let store = RecipeSourceStore::new(&root).unwrap();
    let first_hash = store.store_envelope(&first).unwrap();
    let second_hash = store.store_envelope(&second).unwrap();
    let mut host = compile_managed_scene(&first, &first_hash).unwrap();
    host.authoring = None;
    host.schema_version = 18;
    host.layers.clear();
    host.compositions.clear();
    let host = attach_managed_instance(&host, &first, &first_hash).unwrap();
    let mut host = attach_managed_instance(&host, &second, &second_hash).unwrap();
    // An unrelated root layer and the other instance must survive the theme update.
    let mut unrelated = host.layers[0].clone();
    unrelated.id = "manual".into();
    unrelated.content = rve_scene::Content::Circle { radius: 9.0 };
    host.layers.insert(0, unrelated.clone());
    let other = serde_json::to_vec(&host.authoring_instances[1]).unwrap();
    let path = root.join("scene.json");
    fs::write(&path, serde_json::to_vec_pretty(&host).unwrap()).unwrap();
    let before_hash = rve_project::Project::open(&path).unwrap().content_hash;
    let tokens = root.join("theme.json");
    fs::write(&tokens, br#"{"accent":[0.05,0.2,0.9,1.0]}"#).unwrap();
    let invoke = |hash: &str| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .args([
                "styles",
                "theme",
                path.to_str().unwrap(),
                "--instance",
                "harbor",
                "--expected-hash",
                hash,
                "--tokens",
                tokens.to_str().unwrap(),
            ])
            .output()
            .unwrap()
    };
    let result = invoke(&before_hash);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let response: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(response["changed"], true);
    let updated: rve_scene::Scene = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(updated.layers[0], unrelated);
    assert_eq!(
        serde_json::to_vec(&updated.authoring_instances[1]).unwrap(),
        other
    );
    let bytes = fs::read(&path).unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let count = fs::read_dir(root.join(".rve/recipes")).unwrap().count();
    let new_hash = response["content_hash"].as_str().unwrap();
    let noop = invoke(new_hash);
    assert!(
        noop.status.success(),
        "{}",
        String::from_utf8_lossy(&noop.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&noop.stdout).unwrap()["changed"],
        false
    );
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
    assert_eq!(
        fs::read_dir(root.join(".rve/recipes")).unwrap().count(),
        count
    );
    assert!(!invoke(&before_hash).status.success());
    fs::write(
        &tokens,
        br#"{"accent":[0.0,0.0,0.0,1.0],"accent":[1.0,1.0,1.0,1.0]}"#,
    )
    .unwrap();
    assert!(!invoke(new_hash).status.success());
    fs::write(&tokens, br#"{"unknown":[0.0,0.0,0.0,1.0]}"#).unwrap();
    assert!(!invoke(new_hash).status.success());
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_eq!(
        fs::read_dir(root.join(".rve/recipes")).unwrap().count(),
        count
    );
    fs::write(&tokens, br#"{"accent":[0.05,0.2,0.9,1.0]}"#).unwrap();
    fs::remove_file(root.join(".rve/recipes").join(format!(
        "{}.json",
        response["storage_hash"].as_str().unwrap()
    )))
    .unwrap();
    assert!(!invoke(new_hash).status.success());
    assert_eq!(fs::read(&path).unwrap(), bytes);
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn instance_cli_attaches_composes_and_detaches_without_source() {
    use rve_project::style::{
        RecipeBuild, RecipeDefinition, RecipeRequest, RecipeSourceEnvelope, compile_managed_scene,
    };
    let root = root();
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/held-ink-recipes");
    fs::create_dir_all(root.join("assets/fonts")).unwrap();
    fs::copy(
        fixture.join("assets/fonts/NotoSans-Regular.ttf"),
        root.join("assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let definition: RecipeDefinition = serde_json::from_slice(
        &fs::read(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../presets/recipes/held-ink-v1.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let request: RecipeRequest =
        serde_json::from_slice(&fs::read(fixture.join("harbor.request.json")).unwrap()).unwrap();
    let build = |instance: &str| {
        let mut request = request.clone();
        request.instance_id = instance.into();
        RecipeBuild {
            definition: definition.clone(),
            request,
            timing: None,
            liquid_timing: None,
            liquid_timing_v2: None,
            boil: None,
        }
    };
    let first = build("harbor");
    let second = build("island");
    let envelope = RecipeSourceEnvelope::compiler1(first.clone());
    let storage = blake3::hash(&serde_json::to_vec(&envelope).unwrap())
        .to_hex()
        .to_string();
    let mut host = compile_managed_scene(&envelope, &storage).unwrap();
    host.authoring = None;
    host.schema_version = 18;
    let manual: rve_scene::Layer = serde_json::from_value(serde_json::json!({"id":"manual","content":{"type":"circle","radius":9.0},"color":[1,1,1,1]})).unwrap();
    host.layers = vec![manual.clone()];
    host.compositions.clear();
    let scene = root.join("scene.json");
    fs::write(&scene, serde_json::to_vec_pretty(&host).unwrap()).unwrap();
    let first_path = root.join("first.json");
    let second_path = root.join("second.json");
    fs::write(&first_path, serde_json::to_vec(&first).unwrap()).unwrap();
    fs::write(&second_path, serde_json::to_vec(&second).unwrap()).unwrap();
    let mut current = rve_project::Project::open(&scene).unwrap().content_hash;
    for recipe in [&first_path, &second_path] {
        let result = rve(&[
            "styles",
            "instance",
            "attach",
            scene.to_str().unwrap(),
            "--expected-hash",
            &current,
            "--recipe",
            recipe.to_str().unwrap(),
        ]);
        current = result["content_hash"].as_str().unwrap().into();
    }
    let before: rve_scene::Scene = serde_json::from_slice(&fs::read(&scene).unwrap()).unwrap();
    assert_eq!(before.authoring_instances.len(), 2);
    let other = serde_json::to_vec(&before.authoring_instances[1]).unwrap();
    let before_bytes = fs::read(&scene).unwrap();
    let source_count = fs::read_dir(root.join(".rve/recipes")).unwrap().count();
    let spoof = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "styles",
            "instance",
            "compose",
            scene.to_str().unwrap(),
            "--expected-hash",
            &current,
            "--instance",
            "harbor",
            "--recipe",
            second_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!spoof.status.success());
    assert_eq!(fs::read(&scene).unwrap(), before_bytes);
    assert_eq!(
        fs::read_dir(root.join(".rve/recipes")).unwrap().count(),
        source_count
    );
    let mut edited = first.clone();
    edited.request.theme.get_mut("accent").unwrap()[0] = 0.2;
    fs::write(&first_path, serde_json::to_vec(&edited).unwrap()).unwrap();
    let result = rve(&[
        "styles",
        "instance",
        "compose",
        scene.to_str().unwrap(),
        "--expected-hash",
        &current,
        "--instance",
        "harbor",
        "--recipe",
        first_path.to_str().unwrap(),
    ]);
    current = result["content_hash"].as_str().unwrap().into();
    let changed: rve_scene::Scene = serde_json::from_slice(&fs::read(&scene).unwrap()).unwrap();
    assert_eq!(changed.layers[0], manual);
    assert_eq!(
        serde_json::to_vec(&changed.authoring_instances[1]).unwrap(),
        other
    );
    let source = changed.authoring_instances[0].storage_hash.clone();
    fs::remove_file(root.join(".rve/recipes").join(format!("{source}.json"))).unwrap();
    let result = rve(&[
        "styles",
        "instance",
        "detach",
        scene.to_str().unwrap(),
        "--expected-hash",
        &current,
        "--instance",
        "harbor",
    ]);
    assert_eq!(result["operation"], "detach");
    let detached: rve_scene::Scene = serde_json::from_slice(&fs::read(&scene).unwrap()).unwrap();
    assert_eq!(detached.layers, changed.layers);
    assert_eq!(detached.compositions, changed.compositions);
    assert_eq!(detached.authoring_instances.len(), 1);
    assert_eq!(detached.authoring_instances[0].instance_id, "island");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn inspect_distinguishes_2d_limits_from_native_3d() {
    let scene =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/sync-study/scene.json");
    let info = rve(&["inspect", scene.to_str().unwrap()]);
    let limits = info["limitations"].as_array().unwrap();
    // A 2D rig limitation must not incorrectly rule out the native 3D implementation.
    assert!(
        limits
            .iter()
            .any(|v| v.as_str().is_some_and(|s| s.contains("2D rig skinning")))
    );
    assert!(limits.iter().any(|v| v.as_str().is_some_and(|s| {
        s.contains("native 3D supports bounded linear-blend skinning")
            && s.contains("without mipmaps")
    })));
    assert!(limits.iter().any(|v| {
        v.as_str().is_some_and(|s| {
            s.contains("2D composition cameras") && s.contains("native 3D has a separate camera")
        })
    }));
}

#[test]
fn public_cli_roundtrip_and_lossless_preview() {
    let root = root();
    let project = root.join("demo");
    let project_arg = project.to_str().unwrap();
    let created = rve(&["project", "new", project_arg, "--style", "bauhaus"]);
    let scene = created["scene"].as_str().unwrap();
    let validated = rve(&["validate", scene]);
    assert_eq!(validated["valid"], true);
    // A new CLI project follows the schema published by this build.
    assert_eq!(validated["schema_version"], rve_scene::SCHEMA_VERSION);
    assert_eq!(
        validated["schema_version"],
        rve(&["schema"])["properties"]["schema_version"]["const"]
    );
    assert_eq!(rve(&["inspect", scene])["duration_frames"], 600);
    assert_eq!(
        rve(&["styles", "list"])["styles"].as_array().unwrap().len(),
        3
    );
    let output = root.join("frame.png");
    let output_arg = output.to_str().unwrap();
    let first = rve(&["preview", scene, "--frame", "120", "--output", output_arg]);
    assert_eq!(first["cache_hit"], false);
    assert_eq!(&fs::read(&output).unwrap()[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(
        rve(&["preview", scene, "--frame", "120", "--output", output_arg])["cache_hit"],
        true
    );
    let bad = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["preview", scene, "--frame", "600", "--output", output_arg])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn scene13_brush_cli_validation_preview_cache_and_explicit_migration() {
    let root = root();
    let source = root.join("brush.json");
    let original = serde_json::to_vec_pretty(&brush_contract::document()).unwrap();
    fs::write(&source, &original).unwrap();
    let source_arg = source.to_str().unwrap();
    assert_eq!(rve(&["validate", source_arg])["schema_version"], 13);
    let schema = rve(&["schema", "--version", "13"]);
    assert_eq!(schema["properties"]["schema_version"]["const"], 13);
    assert!(schema["$defs"].get("BrushStroke").is_some());
    let output = root.join("brush.png");
    let first = rve(&[
        "preview",
        source_arg,
        "--frame",
        "0",
        "--output",
        output.to_str().unwrap(),
    ]);
    let second = rve(&[
        "preview",
        source_arg,
        "--frame",
        "19",
        "--output",
        output.to_str().unwrap(),
    ]);
    assert_eq!(first["cache_hit"], false);
    assert_eq!(second["cache_hit"], true);
    assert_eq!(&fs::read(&output).unwrap()[..8], b"\x89PNG\r\n\x1a\n");
    for version in 1..=12 {
        let mut legacy = brush_contract::document();
        legacy["schema_version"] = version.into();
        fs::write(&source, serde_json::to_vec(&legacy).unwrap()).unwrap();
        let rejected = Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(["validate", source_arg])
            .output()
            .unwrap();
        assert!(
            !rejected.status.success(),
            "brush accepted in scene{version}"
        );
    }
    fs::write(&source, &original).unwrap();
    let old_path = root.join("old.json");
    let old = serde_json::json!({"schema_version":12,"name":"Original CLI migration input","width":16,"height":16,
        "fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0,0,0,0],"fonts":[],
        "layers":[{"id":"kept","color":[1,0,0,1],"content":{"type":"rect","width":8,"height":8}}]});
    let old_bytes = serde_json::to_vec_pretty(&old).unwrap();
    fs::write(&old_path, &old_bytes).unwrap();
    let migrated_path = root.join("migrated.json");
    assert_eq!(
        rve(&[
            "migrate",
            old_path.to_str().unwrap(),
            "--output",
            migrated_path.to_str().unwrap(),
            "--target-version",
            "13"
        ])["schema_version"],
        13
    );
    let mut expected: rve_scene::Scene = serde_json::from_value(old).unwrap();
    expected.schema_version = 13;
    let migrated: rve_scene::Scene =
        serde_json::from_slice(&fs::read(&migrated_path).unwrap()).unwrap();
    // Migration changes the explicit version without introducing brush configuration.
    assert_eq!(migrated, expected);
    assert_eq!(fs::read(&old_path).unwrap(), old_bytes);
    assert_eq!(fs::read(&source).unwrap(), original);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn scene14_glyph_cli_validation_held_preview_and_non_destructive_migration() {
    let root = root();
    fs::write(
        root.join("sans.ttf"),
        include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let source = root.join("glyph.json");
    let original = serde_json::to_vec_pretty(&glyph_contract::document()).unwrap();
    fs::write(&source, &original).unwrap();
    let source_arg = source.to_str().unwrap();
    assert_eq!(rve(&["validate", source_arg])["schema_version"], 14);
    let schema = rve(&["schema", "--version", "14"]);
    assert_eq!(schema["properties"]["schema_version"]["const"], 14);
    assert!(schema["$defs"].get("GlyphField").is_some());
    let first_path = root.join("glyph-first.png");
    let held_path = root.join("glyph-held.png");
    let first = rve(&[
        "preview",
        source_arg,
        "--frame",
        "0",
        "--output",
        first_path.to_str().unwrap(),
    ]);
    let held = rve(&[
        "preview",
        source_arg,
        "--frame",
        "19",
        "--output",
        held_path.to_str().unwrap(),
    ]);
    assert_eq!(first["cache_hit"], false);
    assert_eq!(held["cache_hit"], true);
    assert_eq!(first["frame_hash"], held["frame_hash"]);
    assert_eq!(
        fs::read(&first_path).unwrap(),
        fs::read(&held_path).unwrap()
    );
    for version in 1..=13 {
        let mut legacy = glyph_contract::document();
        legacy["schema_version"] = version.into();
        fs::write(&source, serde_json::to_vec(&legacy).unwrap()).unwrap();
        let rejected = Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(["validate", source_arg])
            .output()
            .unwrap();
        assert!(
            !rejected.status.success(),
            "glyph accepted in scene{version}"
        );
    }
    let mut unknown = glyph_contract::document();
    unknown["layers"][0]["mask"]["content"]["field"]["glyph"]["execute"] = true.into();
    fs::write(&source, serde_json::to_vec(&unknown).unwrap()).unwrap();
    let rejected = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["validate", source_arg])
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    fs::write(&source, &original).unwrap();
    let old_path = root.join("old13.json");
    let old = serde_json::json!({"schema_version":13,"name":"Original explicit migration input","width":16,"height":16,
        "fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0,0,0,0],"fonts":[],
        "layers":[{"id":"kept","color":[1,0,0,1],"content":{"type":"rect","width":8,"height":8}}]});
    let old_bytes = serde_json::to_vec_pretty(&old).unwrap();
    fs::write(&old_path, &old_bytes).unwrap();
    let migrated_path = root.join("migrated14.json");
    assert_eq!(
        rve(&[
            "migrate",
            old_path.to_str().unwrap(),
            "--output",
            migrated_path.to_str().unwrap(),
            "--target-version",
            "14",
        ])["schema_version"],
        14
    );
    let mut expected: rve_scene::Scene = serde_json::from_value(old).unwrap();
    expected.schema_version = 14;
    let migrated: rve_scene::Scene =
        serde_json::from_slice(&fs::read(&migrated_path).unwrap()).unwrap();
    // Explicit migration retains legacy content and never invents a glyph-field configuration.
    assert_eq!(migrated, expected);
    assert_eq!(fs::read(&old_path).unwrap(), old_bytes);
    assert_eq!(fs::read(&source).unwrap(), original);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn malformed_arguments_have_structured_errors() {
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["preview", "missing.json", "--frame", "-1"])
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(2));
    let error: Value = serde_json::from_slice(&result.stderr).unwrap();
    assert_eq!(error["error"]["code"], "invalid_arguments");
}

#[test]
fn standalone_recipe_compilation_publishes_a_valid_scene_without_overwrite() {
    let root = root();
    let definition = root.join("definition.json");
    let request = root.join("request.json");
    let scene = root.join("expanded.json");
    fs::write(
        &definition,
        serde_json::to_vec(&serde_json::json!({
            "authoring_version":1,"id":"test-card","revision":1,
            "name":"Original CLI card","description":"A generic, editable rectangle",
            "background":{"type":"token","name":"background"},
            "nodes":[{"type":"layer","layer":{"role":"card",
                "content":{"type":"rect","width":{"type":"literal","value":32.0},
                    "height":{"type":"literal","value":20.0}},
                "color":{"type":"token","name":"ink"},
                "transform":{"x":{"type":"literal","value":12.0},
                    "y":{"type":"literal","value":16.0}}}}]
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        &request,
        serde_json::to_vec(&serde_json::json!({
            "authoring_version":1,"recipe":{"id":"test-card","revision":1},
            "instance_id":"cli-proof","name":"Expanded original card",
            "canvas":{"width":96,"height":64,"fps":{"numerator":30,"denominator":1}},
            "timeline":{"duration_frames":12},"seed":17,
            "theme":{"background":[0.04,0.06,0.1,1.0],"ink":[0.1,0.9,0.7,1.0]}
        }))
        .unwrap(),
    )
    .unwrap();
    let args = [
        "styles",
        "compile",
        definition.to_str().unwrap(),
        request.to_str().unwrap(),
        "--output",
        scene.to_str().unwrap(),
    ];
    let result = rve(&args);
    assert_eq!(result["receipt"]["recipe"]["id"], "test-card");
    assert_eq!(
        rve(&["validate", scene.to_str().unwrap()])["schema_version"],
        rve_scene::SCHEMA_VERSION
    );
    let image = root.join("frame.png");
    let preview = rve(&[
        "preview",
        scene.to_str().unwrap(),
        "--frame",
        "5",
        "--output",
        image.to_str().unwrap(),
        "--no-cache",
    ]);
    assert_eq!(
        (preview["width"].as_u64(), preview["height"].as_u64()),
        (Some(96), Some(64))
    );
    let original = fs::read(&scene).unwrap();
    // The captured report and old sources permit a new theme without replacing the original.
    let report = root.join("compile-report.json");
    fs::write(&report, serde_json::to_vec(&result).unwrap()).unwrap();
    let new_request = root.join("new-request.json");
    let mut changed: Value = serde_json::from_slice(&fs::read(&request).unwrap()).unwrap();
    changed["theme"]["ink"] = serde_json::json!([0.9, 0.2, 0.1, 1.0]);
    fs::write(&new_request, serde_json::to_vec(&changed).unwrap()).unwrap();
    let recomposed = root.join("recomposed.json");
    let recompose_args = [
        "styles",
        "recompose",
        definition.to_str().unwrap(),
        request.to_str().unwrap(),
        report.to_str().unwrap(),
        scene.to_str().unwrap(),
        definition.to_str().unwrap(),
        new_request.to_str().unwrap(),
        "--output",
        recomposed.to_str().unwrap(),
    ];
    let replacement = rve(&recompose_args);
    assert_ne!(
        replacement["receipt"]["source_hash"],
        result["receipt"]["source_hash"]
    );
    assert_eq!(fs::read(&scene).unwrap(), original);
    assert_ne!(fs::read(&recomposed).unwrap(), original);
    let recomposed_bytes = fs::read(&recomposed).unwrap();
    let duplicate_recompose = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(recompose_args)
        .output()
        .unwrap();
    assert!(!duplicate_recompose.status.success());
    assert_eq!(fs::read(&recomposed).unwrap(), recomposed_bytes);
    let bad_report = root.join("bad-report.json");
    let mut forged = result.clone();
    forged["receipt"]["source_hash"] = "forged".into();
    fs::write(&bad_report, serde_json::to_vec(&forged).unwrap()).unwrap();
    let bad_output = root.join("bad-result.json");
    let bad = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "styles",
            "recompose",
            definition.to_str().unwrap(),
            request.to_str().unwrap(),
            bad_report.to_str().unwrap(),
            scene.to_str().unwrap(),
            definition.to_str().unwrap(),
            new_request.to_str().unwrap(),
            "--output",
            bad_output.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    assert!(!bad_output.exists());
    // A manual scene edit must cause conflict before a fresh destination is published.
    let edited = root.join("edited.json");
    let mut doc: Value = serde_json::from_slice(&original).unwrap();
    doc["name"] = "manual change".into();
    fs::write(&edited, serde_json::to_vec(&doc).unwrap()).unwrap();
    let conflict_output = root.join("conflict.json");
    let conflict = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "styles",
            "recompose",
            definition.to_str().unwrap(),
            request.to_str().unwrap(),
            report.to_str().unwrap(),
            edited.to_str().unwrap(),
            definition.to_str().unwrap(),
            new_request.to_str().unwrap(),
            "--output",
            conflict_output.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!conflict.status.success());
    assert!(!conflict_output.exists());
    assert!(String::from_utf8_lossy(&conflict.stderr).contains("current scene differs"));
    let duplicate = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap();
    assert!(!duplicate.status.success());
    assert_eq!(fs::read(&scene).unwrap(), original);
    // The source files remain ordinary data and never become a second authoritative scene.
    assert!(definition.is_file() && request.is_file());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn recipe_cli_rejects_internal_outputs_and_oversized_inputs() {
    let root = root();
    let missing = root.join("missing.json");
    let reserved = root.join(".RvE").join("expanded.json");
    let rejected = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "styles",
            "compile",
            missing.to_str().unwrap(),
            missing.to_str().unwrap(),
            "--output",
            reserved.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let error: Value = serde_json::from_slice(&rejected.stderr).unwrap();
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("reserved")
    );
    assert!(!root.join(".RvE").exists());
    let oversized = root.join("oversized.json");
    fs::write(&oversized, vec![b' '; 1024 * 1024 + 1]).unwrap();
    let output = root.join("never-published.json");
    let rejected = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "styles",
            "compile",
            oversized.to_str().unwrap(),
            missing.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let error: Value = serde_json::from_slice(&rejected.stderr).unwrap();
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("1 MiB")
    );
    assert!(!output.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn versioned_catalogue_and_authoring_schemas_keep_legacy_palette_output() {
    assert_eq!(
        rve(&["styles", "list"])["styles"].as_array().unwrap().len(),
        3
    );
    let catalogue = rve(&["styles", "list", "--catalogue-version", "2"]);
    assert_eq!(catalogue["catalogue_version"], 2);
    let styles = catalogue["styles"].as_array().unwrap();
    assert_eq!(
        styles
            .iter()
            .filter(|s| s["scope"] == "mg_styles_15")
            .count(),
        15
    );
    assert_eq!(catalogue["references"].as_array().unwrap().len(), 8);
    assert!(
        styles
            .iter()
            .all(|s| s["status"]["human_reviewed"]["state"] == "pending")
    );
    // Authoring format revisions are independent of the current expanded-scene version.
    for kind in ["definition", "request"] {
        let schema = rve(&["styles", "schema", "--kind", kind]);
        assert_eq!(schema["properties"]["authoring_version"]["minimum"], 1);
        assert_eq!(schema["properties"]["authoring_version"]["maximum"], 1);
        assert_eq!(schema["additionalProperties"], false);
    }
}

#[test]
fn explicit_versioned_schema_and_non_destructive_migration() {
    let root = root();
    let directory = root.join("project");
    let created = rve(&["project", "new", directory.to_str().unwrap()]);
    let source = created["scene"].as_str().unwrap();
    let mut original: Value = serde_json::from_slice(&fs::read(source).unwrap()).unwrap();
    original["schema_version"] = serde_json::json!(1);
    let bytes = serde_json::to_vec_pretty(&original).unwrap();
    fs::write(source, &bytes).unwrap();
    assert_eq!(rve(&["validate", source])["schema_version"], 1);
    let output = directory.join("v2.json");
    assert_eq!(
        rve(&[
            "migrate",
            source,
            "--output",
            output.to_str().unwrap(),
            "--target-version",
            "2"
        ])["schema_version"],
        2
    );
    assert_eq!(fs::read(source).unwrap(), bytes);
    // The default migration advances into a new file; explicit historical targets stay available.
    let current = directory.join("current.json");
    assert_eq!(
        rve(&["migrate", source, "--output", current.to_str().unwrap()])["schema_version"],
        rve_scene::SCHEMA_VERSION
    );
    assert_eq!(fs::read(source).unwrap(), bytes);
    let migrated: Value = serde_json::from_slice(&fs::read(&current).unwrap()).unwrap();
    // Explicit migration changes the version without assigning recipe ownership.
    assert_eq!(migrated["schema_version"], rve_scene::SCHEMA_VERSION);
    // Migration preserves the legacy global font environment.
    assert!(migrated.get("font_scope").is_none());
    assert!(migrated.get("authoring").is_none());
    assert!(migrated.get("authoring_instances").is_none());
    assert!(migrated["layers"][0].get("text_motion").is_none());
    assert!(migrated["layers"][0].get("karaoke").is_none());
    assert!(migrated.get("rig").is_none());
    assert!(migrated["layers"][0].get("rig_attachment").is_none());
    assert!(migrated["layers"][0].get("rig_playback").is_none());
    // Migrating a legacy scene does not opt into new material or output behavior.
    assert!(migrated.get("output").is_none());
    assert!(migrated["layers"][0].get("backdrop").is_none());
    assert!(migrated["layers"][0].get("geometry").is_none());
    assert!(migrated["layers"][0].get("sampling").is_none());
    let frozen_sixteen = rve(&["schema", "--version", "16"]);
    assert_eq!(
        frozen_sixteen,
        serde_json::from_str::<Value>(include_str!("../../../schema/scene-v16.schema.json"))
            .unwrap()
    );
    let frozen_seventeen = rve(&["schema", "--version", "17"]);
    assert_eq!(
        frozen_seventeen,
        serde_json::from_str::<Value>(include_str!("../../../schema/scene-v17.schema.json"))
            .unwrap()
    );
    let current_schema = rve(&["schema", "--version", "18"]);
    assert_eq!(current_schema["properties"]["schema_version"]["const"], 18);
    assert!(current_schema["properties"].get("authoring").is_some());
    assert!(
        current_schema["properties"]
            .get("authoring_instances")
            .is_some()
    );
    let explicit_eighteen = directory.join("explicit-v18.json");
    assert_eq!(
        rve(&[
            "migrate",
            source,
            "--output",
            explicit_eighteen.to_str().unwrap(),
            "--target-version",
            "18",
        ])["schema_version"],
        18
    );
    // Version is the only difference between the two ownership-free migrations.
    let explicit: Value = serde_json::from_slice(&fs::read(&explicit_eighteen).unwrap()).unwrap();
    let mut latest = migrated.clone();
    latest["schema_version"] = serde_json::json!(18);
    assert_eq!(explicit, latest);
    let downgrade = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "migrate",
            current.to_str().unwrap(),
            "--output",
            directory.join("downgrade.json").to_str().unwrap(),
            "--target-version",
            "17",
        ])
        .output()
        .unwrap();
    assert!(!downgrade.status.success());
    assert!(!directory.join("downgrade.json").exists());
    let frozen_v8 = rve(&["schema", "--version", "8"]);
    assert_eq!(frozen_v8["properties"]["schema_version"]["const"], 8);
    assert!(frozen_v8["properties"].get("output").is_none());
    let frozen_v9 = rve(&["schema", "--version", "9"]);
    assert!(
        frozen_v9["$defs"]["OutputSettings"]["properties"]
            .get("temporal")
            .is_none()
    );
    let explicit_ten = directory.join("explicit-v10.json");
    assert_eq!(
        rve(&[
            "migrate",
            source,
            "--output",
            explicit_ten.to_str().unwrap(),
            "--target-version",
            "10"
        ])["schema_version"],
        10
    );
    let ten: Value = serde_json::from_slice(&fs::read(&explicit_ten).unwrap()).unwrap();
    assert!(
        ten.get("output").is_none(),
        "migration must not enable a shutter"
    );
    let eleven = directory.join("explicit-v11.json");
    assert_eq!(
        rve(&[
            "migrate",
            explicit_ten.to_str().unwrap(),
            "--output",
            eleven.to_str().unwrap(),
            "--target-version",
            "11"
        ])["schema_version"],
        11
    );
    let eleven_document: Value = serde_json::from_slice(&fs::read(&eleven).unwrap()).unwrap();
    assert!(eleven_document["layers"][0].get("geometry").is_none());
    let twelve = directory.join("explicit-v12.json");
    assert_eq!(
        rve(&[
            "migrate",
            eleven.to_str().unwrap(),
            "--output",
            twelve.to_str().unwrap(),
            "--target-version",
            "12"
        ])["schema_version"],
        12
    );
    let twelve_document: Value = serde_json::from_slice(&fs::read(&twelve).unwrap()).unwrap();
    assert!(twelve_document["layers"][0].get("sampling").is_none());
    assert!(twelve_document.get("output").is_none());
    assert_eq!(fs::read(source).unwrap(), bytes);
    let frozen_ten = rve(&["schema", "--version", "10"]);
    assert!(
        frozen_ten["$defs"]["Layer"]["properties"]
            .get("geometry")
            .is_none()
    );
    let latest = rve(&["schema", "--version", "11"]);
    assert!(
        latest["$defs"]["Layer"]["properties"]
            .get("geometry")
            .is_some()
    );
    assert!(
        latest["$defs"]["Layer"]["properties"]
            .get("sampling")
            .is_none()
    );
    let current_schema = rve(&["schema", "--version", "12"]);
    assert_eq!(current_schema["properties"]["schema_version"]["const"], 12);
    assert!(
        current_schema["$defs"]["Layer"]["properties"]
            .get("sampling")
            .is_some()
    );
    assert!(
        current_schema["$defs"]["OutputSettings"]["properties"]
            .get("pixel_canvas")
            .is_some()
    );
    let downgrade = directory.join("downgrade.json");
    let rejected = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "migrate",
            explicit_ten.to_str().unwrap(),
            "--output",
            downgrade.to_str().unwrap(),
            "--target-version",
            "9",
        ])
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    assert!(!downgrade.exists());
    assert_eq!(fs::read(source).unwrap(), bytes);
    assert_eq!(
        rve(&["schema", "--version", "1"])["properties"]["schema_version"]["maximum"],
        1
    );
    assert_eq!(
        rve(&["schema", "--version", "2"])["properties"]["schema_version"]["maximum"],
        2
    );
    let duplicate = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["migrate", source, "--output", output.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(duplicate.status.code(), Some(2));
    assert!(serde_json::from_slice::<Value>(&duplicate.stderr).unwrap()["error"].is_object());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn vector_v4_named_svg_reveal_and_public_validation_share_the_engine() {
    let root = root();
    let source = root.join("scene.json");
    let svg = root.join("source.svg");
    fs::write(&svg, br#"<svg width="64" height="64"><path id="curve" fill="none" stroke="black" d="M8 32H56"/></svg>"#).unwrap();
    let mut value = serde_json::json!({"schema_version":4,"name":"Original CLI vector proof",
        "width":64,"height":64,"fps":{"numerator":30,"denominator":1},"duration_frames":20,
        "background":[0,0,0,0],"fonts":[],"assets":[{"id":"source","path":"source.svg","kind":"svg"}],
        "layers":[{"id":"drawing","color":[0.3,0.8,1,1],"content":{"type":"vector","shape":{
            "source":{"type":"svg_path","asset":"source","path_id":"curve"},"fill":false,
            "stroke":{"width":6,"line_cap":"round"},"reveal":{"keyframes":[
                {"frame":0,"range":{"start":0,"end":0}},
                {"frame":10,"range":{"start":0,"end":1}}]}}}}]});
    fs::write(&source, serde_json::to_vec(&value).unwrap()).unwrap();
    let source_arg = source.to_str().unwrap();
    assert_eq!(rve(&["validate", source_arg])["schema_version"], 4);
    let png = root.join("drawing.png");
    let png_arg = png.to_str().unwrap();
    let early = rve(&["preview", source_arg, "--frame", "0", "--output", png_arg]);
    let early_png = fs::read(&png).unwrap();
    let full = rve(&["preview", source_arg, "--frame", "10", "--output", png_arg]);
    assert_ne!(early["cache_key"], full["cache_key"]);
    assert_ne!(early_png, fs::read(&png).unwrap());
    assert_eq!(
        rve(&["preview", source_arg, "--frame", "11", "--output", png_arg])["cache_hit"],
        true
    );
    // Missing geometry is rejected at validation/admission, before an output or edit is published.
    value["layers"][0]["content"]["shape"]["source"]["path_id"] = serde_json::json!("missing");
    fs::write(&source, serde_json::to_vec(&value).unwrap()).unwrap();
    let bad = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["validate", source_arg])
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(2));
    assert!(serde_json::from_slice::<Value>(&bad.stderr).unwrap()["error"].is_object());
    // Frozen scene versions reject the new content variant instead of silently accepting v4 data.
    value["schema_version"] = serde_json::json!(3);
    fs::write(&source, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(
        !Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(["validate", source_arg])
            .output()
            .unwrap()
            .status
            .success()
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn persistent_json_adapter_shares_engine_state_and_recovers_from_bad_lines() {
    use std::{io::Write, process::Stdio};
    let root = root();
    let mut child = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["agent", "--root", root.to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for request in [
        serde_json::json!({"id":1,"op":"create_project","args":{"directory":"demo","style":"flat-vector"}}),
        serde_json::json!({"id":2,"op":"inspect_project","args":{"scene":"demo/scene.json"}}),
        serde_json::json!({"id":3,"op":"preview_frame","args":{"scene":"demo/scene.json","frame":0,"output":"frame.png","backend":"cpu","cache":true}}),
        serde_json::json!({"id":4,"op":"inspect_project","args":{"scene":"../escape.json"}}),
    ] {
        writeln!(input, "{request}").unwrap();
    }
    input.write_all(b"{bad json}\n").unwrap();
    // A hostile line cannot grow the adapter buffer or prevent the next valid request.
    input.write_all(&vec![b'x'; 8 * 1024 * 1024 + 17]).unwrap();
    input
        .write_all(b"\n{\"id\":5,\"op\":\"list_styles\"}\n")
        .unwrap();
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let replies = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(replies.len(), 7);
    assert_eq!(
        replies[0]["result"]["content_hash"],
        replies[1]["result"]["content_hash"]
    );
    assert_eq!(replies[2]["result"]["frame"], 0);
    assert_eq!(replies[3]["error"]["code"], "unsafe_path");
    assert_eq!(replies[4]["error"]["code"], "invalid_request");
    assert_eq!(replies[5]["error"]["code"], "invalid_request");
    assert!(replies[6]["result"].as_array().unwrap().len() >= 3);
    assert!(root.join("frame.png").is_file());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn json_adapter_compiles_typed_recipe_with_held_vector_overlay() {
    use std::{io::Write, process::Stdio};
    let root = root();
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    fs::create_dir_all(root.join("assets/fonts")).unwrap();
    fs::copy(
        workspace.join("assets/fonts/NotoSans-Regular.ttf"),
        root.join("assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let read = |path: &str| -> Value {
        serde_json::from_slice(&fs::read(workspace.join(path)).unwrap()).unwrap()
    };
    let recipe = serde_json::json!({"definition":read("presets/recipes/held-ink-v1.json"),
        "request":read("examples/held-ink-recipes/harbor-timed.request.json"),
        "boil":read("examples/held-ink-recipes/harbor.boil.json"),"timing":read("examples/held-ink-recipes/wake-timing.json")});
    let mut child = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["agent", "--root"])
        .arg(&root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(
        input,
        "{}",
        serde_json::json!({"id":1,"op":"add_scene","args":{"scene":"made.json","recipe":recipe}})
    )
    .unwrap();
    writeln!(
        input,
        "{}",
        serde_json::json!({"id":2,"op":"inspect_project","args":{"scene":"made.json"}})
    )
    .unwrap();
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let replies = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0]["result"]["schema_version"], 11);
    assert_eq!(replies[0]["result"]["recipe"]["type"], "boil");
    assert_eq!(
        replies[0]["result"]["content_hash"],
        replies[1]["result"]["content_hash"]
    );
    assert!(root.join("made.json").is_file());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn uncached_export_matches_default_without_persisting_frames() {
    let root = root();
    let scene = root.join("scene.json");
    let document = serde_json::json!({"schema_version":2,"name":"uncached export","width":64,"height":64,
        "fps":{"numerator":30,"denominator":1},"duration_frames":6,"background":[0,0,0,1],"fonts":[],
        "layers":[{"id":"circle","content":{"type":"circle","radius":8},"color":[1,0,0,1],"transform":{"x":12,"y":32},
        "animations":[{"property":"x","keyframes":[{"frame":0,"value":12},{"frame":5,"value":32}]}]}]});
    fs::write(&scene, serde_json::to_vec(&document).unwrap()).unwrap();
    let scene_arg = scene.to_str().unwrap();
    let uncached_path = root.join("uncached.mp4");
    let uncached = rve(&[
        "render",
        scene_arg,
        "--output",
        uncached_path.to_str().unwrap(),
        "--no-frame-cache",
    ]);
    assert_eq!(uncached["frame_cache"], "disabled");
    assert_eq!(uncached["stats"]["source"]["frames_requested"], 6);
    assert_eq!(uncached["stats"]["source"]["rendered_output_frames"], 6);
    assert_eq!(uncached["stats"]["source"]["cache_hits"], 0);
    assert_eq!(uncached["stats"]["source"]["cache_misses"], 0);
    assert!(!root.join(".rve/cache").exists());
    let pipeline_path = root.join("pipeline.mp4");
    let pipeline = rve(&[
        "render",
        scene_arg,
        "--output",
        pipeline_path.to_str().unwrap(),
        "--no-frame-cache",
        "--pipeline",
    ]);
    assert_eq!(pipeline["video_execution"], "pipelined");
    assert_eq!(pipeline["frame_cache"], "disabled");
    assert_eq!(pipeline["stats"]["source"]["frames_requested"], 6);
    assert_eq!(pipeline["stats"]["source"]["rendered_output_frames"], 6);
    assert!(!root.join(".rve/cache").exists());
    // The scheduling change must not alter the resulting encoded movie.
    assert_eq!(
        fs::read(&uncached_path).unwrap(),
        fs::read(pipeline_path).unwrap()
    );
    let cached_path = root.join("cached.mp4");
    let cached = rve(&[
        "render",
        scene_arg,
        "--output",
        cached_path.to_str().unwrap(),
        "--video-codec",
        "av1",
    ]);
    assert!(cached.get("frame_cache").is_none());
    assert_eq!(cached["stats"]["source"]["cache_misses"], 6);
    // Both paths submit identical source frames and perform the same deterministic encode.
    assert_eq!(
        fs::read(uncached_path).unwrap(),
        fs::read(cached_path).unwrap()
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn vector_cues_map_inline_line_corners_to_fractional_sample_clock() {
    let root = root();
    let path = root.join("line.json");
    let mut scene = serde_json::json!({"schema_version":4,"name":"original cue study","width":64,"height":64,
        "fps":{"numerator":30000,"denominator":1001},"duration_frames":120,"background":[0,0,0,1],"fonts":[],
        "layers":[{"id":"trace","content":{"type":"vector","shape":{"source":{"type":"inline","path":{"commands":[
            {"type":"move","to":[0,0]},{"type":"line","to":[3,0]},{"type":"line","to":[3,4]}]}},
            "fill":false,"stroke":{"width":1},"reveal":{"keyframes":[{"frame":10,"range":{"start":0,"end":0}},
            {"frame":110,"range":{"start":0,"end":1}}]}}},"color":[1,1,1,1]}]});
    fs::write(&path, serde_json::to_vec(&scene).unwrap()).unwrap();
    let result = rve(&["vector-cues", path.to_str().unwrap(), "--layer", "trace"]);
    assert_eq!(result["landmarks"][0]["frame"], 53);
    assert_eq!(result["landmarks"][0]["sample"], 84_884);
    assert_eq!(result["landmarks"][1]["frame"], 110);
    assert_eq!(result["landmarks"][1]["sample"], 176_176);
    assert_eq!(result["sample_rounding"], "floor");
    assert!(result.get("flatten_tolerance").is_none());
    // A static collinear cubic shares the renderer's transform-dependent tolerance.
    scene["layers"][0]["content"]["shape"]["source"]["path"]["commands"][1] =
        serde_json::json!({"type":"cubic","control1":[1,0],"control2":[2,0],"to":[3,0]});
    fs::write(&path, serde_json::to_vec(&scene).unwrap()).unwrap();
    let curved = rve(&["vector-cues", path.to_str().unwrap(), "--layer", "trace"]);
    assert_eq!(curved["landmarks"][0]["frame"], 53);
    assert_eq!(curved["landmarks"][0]["sample"], 84_884);
    assert!((curved["flatten_tolerance"].as_f64().unwrap() - 0.01 / 2.0_f64.sqrt()).abs() < 1e-15);
    // The captured named SVG source resolves to the same authored centerline.
    fs::write(root.join("drawing.svg"), br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><path id="trace" fill="none" stroke="black" d="M0 0 C1 0 2 0 3 0 L3 4"/></svg>"#).unwrap();
    scene["assets"] = serde_json::json!([{"id":"drawing","path":"drawing.svg","kind":"svg"}]);
    scene["layers"][0]["content"]["shape"]["source"] =
        serde_json::json!({"type":"svg_path","asset":"drawing","path_id":"trace"});
    fs::write(&path, serde_json::to_vec(&scene).unwrap()).unwrap();
    let svg = rve(&["vector-cues", path.to_str().unwrap(), "--layer", "trace"]);
    assert_eq!(svg["landmarks"], curved["landmarks"]);
    scene["layers"][0]["transform"] =
        serde_json::json!({"scale_x":2,"scale_y":1,"rotation_degrees":30});
    fs::write(&path, serde_json::to_vec(&scene).unwrap()).unwrap();
    let scaled = rve(&["vector-cues", path.to_str().unwrap(), "--layer", "trace"]);
    assert!((scaled["flatten_tolerance"].as_f64().unwrap() - 0.01 / 5.0_f64.sqrt()).abs() < 1e-15);
    scene["layers"][0]["content"]["shape"]["source"]["path_id"] = "missing".into();
    fs::write(&path, serde_json::to_vec(&scene).unwrap()).unwrap();
    let missing = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["vector-cues", path.to_str().unwrap(), "--layer", "trace"])
        .output()
        .unwrap();
    assert!(!missing.status.success());
    scene["layers"][0]["content"]["shape"]["source"]["path_id"] = "trace".into();
    // A dynamic transform would change curve flattening over time and must not be guessed.
    scene["layers"][0]["animations"] = serde_json::json!([{"property":"scale_x","keyframes":[{"frame":0,"value":1},{"frame":119,"value":2}]}]);
    fs::write(&path, serde_json::to_vec(&scene).unwrap()).unwrap();
    let rejected = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["vector-cues", path.to_str().unwrap(), "--layer", "trace"])
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("static unprojected"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn timed_recipe_cli_uses_events_and_retains_exclusive_publication() {
    let root = root();
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let source = workspace.join("examples/line-recipes");
    fs::create_dir_all(root.join("assets/fonts")).unwrap();
    fs::copy(
        source.join("assets/ridge.svg"),
        root.join("assets/ridge.svg"),
    )
    .unwrap();
    fs::copy(
        source.join("assets/fonts/NotoSans-Regular.ttf"),
        root.join("assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let definition = workspace.join("presets/recipes/line-study-v1.json");
    let timing = workspace.join("presets/recipes/line-study-timing-v1.json");
    let request = source.join("ridge-timed.request.json");
    let scene = root.join("timed.json");
    let args = [
        "styles",
        "compile",
        definition.to_str().unwrap(),
        request.to_str().unwrap(),
        "--timing",
        timing.to_str().unwrap(),
        "--output",
        scene.to_str().unwrap(),
    ];
    let output = rve(&args);
    assert_eq!(output["timing_source_hash"].as_str().unwrap().len(), 64);
    let bytes = fs::read(&scene).unwrap();
    let doc: Value = serde_json::from_slice(&bytes).unwrap();
    let layer = doc["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == "r.ridge.drawing")
        .unwrap();
    assert_eq!(
        layer["content"]["shape"]["reveal"]["keyframes"][0]["frame"],
        15
    );
    assert_eq!(
        layer["content"]["shape"]["reveal"]["keyframes"][1]["frame"],
        95
    );
    assert!(
        !Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(args)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(fs::read(&scene).unwrap(), bytes);
    // Without the explicit overlay the original frame-150 reveal cannot fit a 120-frame request.
    let plain = root.join("plain.json");
    let failed = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "styles",
            "compile",
            definition.to_str().unwrap(),
            request.to_str().unwrap(),
            "--output",
            plain.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!failed.status.success());
    assert!(!plain.exists());
    let report = root.join("timed-report.json");
    fs::write(&report, serde_json::to_vec(&output).unwrap()).unwrap();
    let next_request = root.join("next-request.json");
    let mut next: Value = serde_json::from_slice(&fs::read(&request).unwrap()).unwrap();
    next["timeline"]["events"]["draw_start"] = 35.into();
    next["timeline"]["events"]["draw_end"] = 105.into();
    fs::write(&next_request, serde_json::to_vec(&next).unwrap()).unwrap();
    let changed_scene = root.join("changed.json");
    let recompose = [
        "styles",
        "recompose",
        definition.to_str().unwrap(),
        request.to_str().unwrap(),
        report.to_str().unwrap(),
        scene.to_str().unwrap(),
        definition.to_str().unwrap(),
        next_request.to_str().unwrap(),
        "--old-timing",
        timing.to_str().unwrap(),
        "--new-timing",
        timing.to_str().unwrap(),
        "--output",
        changed_scene.to_str().unwrap(),
    ];
    let changed_report = rve(&recompose);
    assert_ne!(
        output["timing_source_hash"],
        changed_report["timing_source_hash"]
    );
    let changed: Value = serde_json::from_slice(&fs::read(&changed_scene).unwrap()).unwrap();
    let layer = changed["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == "r.ridge.drawing")
        .unwrap();
    assert_eq!(
        layer["content"]["shape"]["reveal"]["keyframes"][0]["frame"],
        35
    );
    assert_eq!(
        layer["content"]["shape"]["reveal"]["keyframes"][1]["frame"],
        105
    );
    assert_eq!(fs::read(&scene).unwrap(), bytes);
    let forged_report = root.join("forged-report.json");
    let mut forged = output.clone();
    forged["timing_source_hash"] = "forged".into();
    fs::write(&forged_report, serde_json::to_vec(&forged).unwrap()).unwrap();
    let blocked = root.join("blocked.json");
    let forged_attempt = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "styles",
            "recompose",
            definition.to_str().unwrap(),
            request.to_str().unwrap(),
            forged_report.to_str().unwrap(),
            scene.to_str().unwrap(),
            definition.to_str().unwrap(),
            next_request.to_str().unwrap(),
            "--old-timing",
            timing.to_str().unwrap(),
            "--new-timing",
            timing.to_str().unwrap(),
            "--output",
            blocked.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!forged_attempt.status.success());
    assert!(String::from_utf8_lossy(&forged_attempt.stderr).contains("timing source hash"));
    assert!(!blocked.exists());
    // A real on-disk manual edit must be rejected before a new output is created.
    let edited_path = root.join("edited.json");
    let mut edited: Value = serde_json::from_slice(&bytes).unwrap();
    edited["name"] = "manual change".into();
    fs::write(&edited_path, serde_json::to_vec(&edited).unwrap()).unwrap();
    let edited_attempt = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "styles",
            "recompose",
            definition.to_str().unwrap(),
            request.to_str().unwrap(),
            report.to_str().unwrap(),
            edited_path.to_str().unwrap(),
            definition.to_str().unwrap(),
            next_request.to_str().unwrap(),
            "--old-timing",
            timing.to_str().unwrap(),
            "--new-timing",
            timing.to_str().unwrap(),
            "--output",
            blocked.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!edited_attempt.status.success());
    assert!(String::from_utf8_lossy(&edited_attempt.stderr).contains("current scene differs"));
    assert!(!blocked.exists());
    // Timed-to-untimed and untimed-to-timed use explicit sources and preserve the same identity.
    let untimed_request = source.join("ridge.request.json");
    let untimed_scene = root.join("untimed.json");
    let untimed_report = rve(&[
        "styles",
        "recompose",
        definition.to_str().unwrap(),
        request.to_str().unwrap(),
        report.to_str().unwrap(),
        scene.to_str().unwrap(),
        definition.to_str().unwrap(),
        untimed_request.to_str().unwrap(),
        "--old-timing",
        timing.to_str().unwrap(),
        "--output",
        untimed_scene.to_str().unwrap(),
    ]);
    assert!(untimed_report.get("timing_source_hash").is_none());
    assert_eq!(
        fs::read(&untimed_scene).unwrap(),
        fs::read(source.join("ridge.scene.json")).unwrap()
    );
    let saved_untimed_report = root.join("untimed-report.json");
    fs::write(
        &saved_untimed_report,
        serde_json::to_vec(&untimed_report).unwrap(),
    )
    .unwrap();
    let retimed = root.join("retimed.json");
    let retimed_report = rve(&[
        "styles",
        "recompose",
        definition.to_str().unwrap(),
        untimed_request.to_str().unwrap(),
        saved_untimed_report.to_str().unwrap(),
        untimed_scene.to_str().unwrap(),
        definition.to_str().unwrap(),
        next_request.to_str().unwrap(),
        "--new-timing",
        timing.to_str().unwrap(),
        "--output",
        retimed.to_str().unwrap(),
    ]);
    assert_eq!(
        retimed_report["timing_source_hash"],
        changed_report["timing_source_hash"]
    );
    assert_eq!(
        fs::read(retimed).unwrap(),
        fs::read(&changed_scene).unwrap()
    );
    assert!(
        !Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(recompose)
            .output()
            .unwrap()
            .status
            .success()
    );
    let schema = rve(&["styles", "schema", "--kind", "timing"]);
    let published: Value = serde_json::from_slice(
        &fs::read(workspace.join("schema/recipe-timing-overlay-v1.schema.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(schema, published);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn liquid_timing_cli_recomposes_only_matching_sources_and_exclusive_outputs() {
    let root = root();
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let source = workspace.join("examples/liquid-recipes");
    fs::create_dir(root.join("assets")).unwrap();
    fs::copy(
        source.join("assets/NotoSans-Regular.ttf"),
        root.join("assets/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let definition = workspace.join("presets/recipes/liquid-study-v1.json");
    let overlay = workspace.join("presets/recipes/liquid-study-timing-v1.json");
    let old_request = source.join("tidal-blob-timed.request.json");
    let new_request = source.join("tidal-blob-retimed.request.json");
    let old_scene = root.join("old.json");
    let old_report = rve(&[
        "styles",
        "compile",
        definition.to_str().unwrap(),
        old_request.to_str().unwrap(),
        "--liquid-timing",
        overlay.to_str().unwrap(),
        "--output",
        old_scene.to_str().unwrap(),
    ]);
    assert_eq!(old_report["timing_source_hash"].as_str().unwrap().len(), 64);
    let old_file = root.join("old-report.json");
    fs::write(&old_file, serde_json::to_vec(&old_report).unwrap()).unwrap();
    let new_scene = root.join("new.json");
    let recompose = [
        "styles",
        "recompose",
        definition.to_str().unwrap(),
        old_request.to_str().unwrap(),
        old_file.to_str().unwrap(),
        old_scene.to_str().unwrap(),
        definition.to_str().unwrap(),
        new_request.to_str().unwrap(),
        "--old-liquid-timing",
        overlay.to_str().unwrap(),
        "--new-liquid-timing",
        overlay.to_str().unwrap(),
        "--output",
        new_scene.to_str().unwrap(),
    ];
    let changed = rve(&recompose);
    let direct = root.join("direct.json");
    let direct_report = rve(&[
        "styles",
        "compile",
        definition.to_str().unwrap(),
        new_request.to_str().unwrap(),
        "--liquid-timing",
        overlay.to_str().unwrap(),
        "--output",
        direct.to_str().unwrap(),
    ]);
    assert_eq!(changed["receipt"], direct_report["receipt"]);
    assert_eq!(
        changed["timing_source_hash"],
        direct_report["timing_source_hash"]
    );
    assert_eq!(fs::read(&new_scene).unwrap(), fs::read(&direct).unwrap());
    let scene: Value = serde_json::from_slice(&fs::read(&new_scene).unwrap()).unwrap();
    let field = scene["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|layer| layer["content"]["type"] == "liquid_field")
        .unwrap();
    assert_eq!(
        field["content"]["field"]["blobs"][0]["animations"][0]["keyframes"][1]["frame"],
        75
    );
    // Existing outputs remain unchanged and the old source hash is mandatory.
    assert!(
        !Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(recompose)
            .output()
            .unwrap()
            .status
            .success()
    );
    let mut forged = old_report;
    forged["timing_source_hash"] = "0".repeat(64).into();
    fs::write(&old_file, serde_json::to_vec(&forged).unwrap()).unwrap();
    let blocked = root.join("blocked.json");
    let attempt = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "styles",
            "recompose",
            definition.to_str().unwrap(),
            old_request.to_str().unwrap(),
            old_file.to_str().unwrap(),
            old_scene.to_str().unwrap(),
            definition.to_str().unwrap(),
            new_request.to_str().unwrap(),
            "--old-liquid-timing",
            overlay.to_str().unwrap(),
            "--new-liquid-timing",
            overlay.to_str().unwrap(),
            "--output",
            blocked.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!attempt.status.success());
    assert!(!blocked.exists());
    let published: Value = serde_json::from_slice(
        &fs::read(workspace.join("schema/recipe-liquid-timing-overlay-v1.schema.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        rve(&["styles", "schema", "--kind", "liquid-timing"]),
        published
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn independent_liquid_timing_cli_supports_v1_to_v2_recomposition() {
    let root = root();
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let source = workspace.join("examples/liquid-recipes");
    fs::create_dir(root.join("assets")).unwrap();
    fs::copy(
        source.join("assets/NotoSans-Regular.ttf"),
        root.join("assets/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let definition = workspace.join("presets/recipes/liquid-study-v1.json");
    let v1 = workspace.join("presets/recipes/liquid-study-timing-v1.json");
    let v2 = workspace.join("presets/recipes/liquid-study-independent-timing-v2.json");
    let request = source.join("tidal-independent.request.json");
    let old_scene = root.join("old.json");
    let old = rve(&[
        "styles",
        "compile",
        definition.to_str().unwrap(),
        request.to_str().unwrap(),
        "--liquid-timing",
        v1.to_str().unwrap(),
        "--output",
        old_scene.to_str().unwrap(),
    ]);
    let old_report = root.join("old-report.json");
    fs::write(&old_report, serde_json::to_vec(&old).unwrap()).unwrap();
    let scene = root.join("v2.json");
    let changed = rve(&[
        "styles",
        "recompose",
        definition.to_str().unwrap(),
        request.to_str().unwrap(),
        old_report.to_str().unwrap(),
        old_scene.to_str().unwrap(),
        definition.to_str().unwrap(),
        request.to_str().unwrap(),
        "--old-liquid-timing",
        v1.to_str().unwrap(),
        "--new-liquid-timing",
        v2.to_str().unwrap(),
        "--output",
        scene.to_str().unwrap(),
    ]);
    let direct = root.join("direct.json");
    let compiled = rve(&[
        "styles",
        "compile",
        definition.to_str().unwrap(),
        request.to_str().unwrap(),
        "--liquid-timing",
        v2.to_str().unwrap(),
        "--output",
        direct.to_str().unwrap(),
    ]);
    assert_eq!(changed["receipt"], compiled["receipt"]);
    assert_eq!(
        changed["timing_source_hash"],
        compiled["timing_source_hash"]
    );
    assert_eq!(fs::read(&scene).unwrap(), fs::read(&direct).unwrap());
    let data: Value = serde_json::from_slice(&fs::read(&scene).unwrap()).unwrap();
    let field = &data["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|layer| layer["content"]["type"] == "liquid_field")
        .unwrap()["content"]["field"];
    assert_eq!(
        field["blobs"][0]["animations"][0]["keyframes"][1]["frame"],
        45
    );
    assert_eq!(
        field["blobs"][2]["animations"][1]["keyframes"][1]["frame"],
        100
    );
    assert_eq!(
        field["blobs"][1]["animations"][0]["keyframes"][1]["frame"],
        95
    );
    let published: Value = serde_json::from_slice(
        &fs::read(workspace.join("schema/recipe-liquid-timing-overlay-v2.schema.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        rve(&["styles", "schema", "--kind", "liquid-timing-v2"]),
        published
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn combined_vector_liquid_timing_cli_recomposes_both_sources() {
    let root = root();
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let source = workspace.join("examples/liquid-recipes");
    fs::create_dir(root.join("assets")).unwrap();
    fs::copy(
        source.join("assets/NotoSans-Regular.ttf"),
        root.join("assets/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let mut definition: Value = serde_json::from_slice(
        &fs::read(workspace.join("presets/recipes/liquid-study-v1.json")).unwrap(),
    )
    .unwrap();
    let mut trace = definition["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["layer"]["role"] == "flow")
        .unwrap()
        .clone();
    trace["layer"]["role"] = "trace".into();
    trace["layer"]["content"] = serde_json::json!({"type":"vector","shape":{"source":{"type":"inline","path":{"commands":[{"type":"move","to":[0,0]},{"type":"line","to":[50,0]}]}},"fill":false,"stroke":{"width":2},"reveal":{"keyframes":[{"frame":0,"range":{"start":0,"end":0}},{"frame":250,"range":{"start":0,"end":1}}]}}});
    definition["nodes"].as_array_mut().unwrap().push(trace);
    let definition_path = root.join("definition.json");
    fs::write(&definition_path, serde_json::to_vec(&definition).unwrap()).unwrap();
    let mut request: Value =
        serde_json::from_slice(&fs::read(source.join("tidal-blob-timed.request.json")).unwrap())
            .unwrap();
    request["timeline"]["events"]["draw_start"] = 10.into();
    request["timeline"]["events"]["draw_end"] = 100.into();
    let old_request = root.join("old-request.json");
    fs::write(&old_request, serde_json::to_vec(&request).unwrap()).unwrap();
    request["timeline"]["events"]["draw_end"] = 120.into();
    request["timeline"]["events"]["gather"] = 65.into();
    let next_request = root.join("next-request.json");
    fs::write(&next_request, serde_json::to_vec(&request).unwrap()).unwrap();
    let vector = root.join("vector.json");
    fs::write(&vector,br#"{"timing_version":1,"bindings":[{"role_path":["trace"],"start":{"type":"event","name":"draw_start"},"end":{"type":"event","name":"draw_end"}}]}"#).unwrap();
    let liquid = workspace.join("presets/recipes/liquid-study-timing-v1.json");
    let old_scene = root.join("old-scene.json");
    let old = rve(&[
        "styles",
        "compile",
        definition_path.to_str().unwrap(),
        old_request.to_str().unwrap(),
        "--timing",
        vector.to_str().unwrap(),
        "--liquid-timing",
        liquid.to_str().unwrap(),
        "--output",
        old_scene.to_str().unwrap(),
    ]);
    let report = root.join("old-report.json");
    fs::write(&report, serde_json::to_vec(&old).unwrap()).unwrap();
    let scene = root.join("new-scene.json");
    let output = rve(&[
        "styles",
        "recompose",
        definition_path.to_str().unwrap(),
        old_request.to_str().unwrap(),
        report.to_str().unwrap(),
        old_scene.to_str().unwrap(),
        definition_path.to_str().unwrap(),
        next_request.to_str().unwrap(),
        "--old-timing",
        vector.to_str().unwrap(),
        "--old-liquid-timing",
        liquid.to_str().unwrap(),
        "--new-timing",
        vector.to_str().unwrap(),
        "--new-liquid-timing",
        liquid.to_str().unwrap(),
        "--output",
        scene.to_str().unwrap(),
    ]);
    let direct = root.join("direct-scene.json");
    let expected = rve(&[
        "styles",
        "compile",
        definition_path.to_str().unwrap(),
        next_request.to_str().unwrap(),
        "--timing",
        vector.to_str().unwrap(),
        "--liquid-timing",
        liquid.to_str().unwrap(),
        "--output",
        direct.to_str().unwrap(),
    ]);
    assert_eq!(output["receipt"], expected["receipt"]);
    assert_eq!(output["timing_source_hash"], expected["timing_source_hash"]);
    assert_eq!(fs::read(scene).unwrap(), fs::read(direct).unwrap());
    fs::remove_dir_all(root).unwrap();
}
