use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

struct TestRoot(PathBuf);

impl TestRoot {
    fn new() -> Self {
        // Keep test projects, temporary files, and process caches on the KIOXIA checkout.
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "cli-edit-assets-{}-{}",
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
        // Remove only this test's unique fixture directory.
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(root: &TestRoot, args: &[&str]) -> Output {
    // Keep subprocess scratch and caches beside the test project on the external SSD.
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .env("TMPDIR", root.path("tmp"))
        .env("XDG_CACHE_HOME", root.path("cache"))
        .output()
        .unwrap()
}

fn success(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn project(root: &TestRoot) -> (PathBuf, Value, Vec<u8>) {
    let directory = root.path("project");
    success(run(
        root,
        &[
            "project",
            "new",
            directory.to_str().unwrap(),
            "--style",
            "flat-vector",
        ],
    ));
    let scene_path = directory.join("scene.json");
    let original = fs::read(&scene_path).unwrap();
    let scene: Value = serde_json::from_slice(&original).unwrap();
    (scene_path, scene, original)
}

fn request(root: &TestRoot, name: &str, operations: Value) -> PathBuf {
    let path = root.path(&format!("{name}.json"));
    fs::write(
        &path,
        serde_json::to_vec(&json!({"version": 1, "operations": operations})).unwrap(),
    )
    .unwrap();
    path
}

fn edit(root: &TestRoot, source: &Path, ops: &Path, output: &Path) -> Output {
    run(
        root,
        &[
            "edit",
            source.to_str().unwrap(),
            "--ops",
            ops.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ],
    )
}

fn svg(color: &str) -> &'static [u8] {
    match color {
        "red" => b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"8\" height=\"8\"><rect width=\"8\" height=\"8\" fill=\"#f00\"/></svg>",
        _ => b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"8\" height=\"8\"><circle cx=\"4\" cy=\"4\" r=\"3\" fill=\"#00f\"/></svg>",
    }
}

#[test]
fn add_asset_and_replace_layer_content_are_published_together() {
    let root = TestRoot::new();
    let (source, scene, original) = project(&root);
    let project_dir = source.parent().unwrap();
    fs::create_dir_all(project_dir.join("art")).unwrap();
    fs::write(project_dir.join("art/new.svg"), svg("red")).unwrap();
    let layer_id = scene["layers"][0]["id"].as_str().unwrap();
    let ops = request(
        &root,
        "add-svg",
        json!([
            {"type":"add_asset", "asset":{"id":"new-art","path":"art/new.svg","kind":"svg"}},
            {"type":"replace_layer_content", "id":layer_id, "content":{"type":"svg","asset":"new-art","width":64,"height":64}}
        ]),
    );
    let output = project_dir.join("with-art.json");
    let result = success(edit(&root, &source, &ops, &output));
    assert_eq!(result["operations"], 2);
    assert_eq!(fs::read(&source).unwrap(), original);

    let edited: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
    assert!(edited["assets"].as_array().unwrap().iter().any(|asset| {
        asset["id"] == "new-art" && asset["path"] == "art/new.svg" && asset["kind"] == "svg"
    }));
    assert_eq!(edited["layers"][0]["content"]["asset"], "new-art");
    success(run(&root, &["validate", output.to_str().unwrap()]));
    // Exercise asset loading through a real renderer, not just JSON validation.
    let preview = project_dir.join("new-art-preview.png");
    success(run(
        &root,
        &[
            "preview",
            output.to_str().unwrap(),
            "--frame",
            "0",
            "--output",
            preview.to_str().unwrap(),
        ],
    ));
    assert!(fs::metadata(preview).unwrap().len() > 0);
}

#[test]
fn replace_and_remove_unreferenced_assets_and_add_replace_remove_fonts() {
    let root = TestRoot::new();
    let (source, scene, _) = project(&root);
    let project_dir = source.parent().unwrap();
    fs::create_dir_all(project_dir.join("art")).unwrap();
    fs::write(project_dir.join("art/first.svg"), svg("red")).unwrap();
    fs::write(project_dir.join("art/second.svg"), svg("blue")).unwrap();
    let existing_font = scene["fonts"][0]["path"].as_str().unwrap();
    let font_path = project_dir.join(existing_font);
    let second_font_path = project_dir.join("fonts/alternate.ttf");
    fs::create_dir_all(second_font_path.parent().unwrap()).unwrap();
    fs::copy(font_path, &second_font_path).unwrap();

    let ops = request(
        &root,
        "asset-font-lifecycle",
        json!([
            {"type":"add_asset", "asset":{"id":"unused-art","path":"art/first.svg","kind":"svg"}},
            {"type":"replace_asset", "asset":{"id":"unused-art","path":"art/second.svg","kind":"svg"}},
            {"type":"remove_asset", "id":"unused-art"},
            {"type":"add_font", "font":{"id":"alternate","path":"fonts/alternate.ttf","family":"Noto Sans Alternate"}},
            {"type":"replace_font", "font":{"id":"alternate","path":"fonts/alternate.ttf","family":"Alternate Family"}}
        ]),
    );
    let output = project_dir.join("asset-font-lifecycle.json");
    success(edit(&root, &source, &ops, &output));
    let edited: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
    assert!(
        edited
            .get("assets")
            .and_then(Value::as_array)
            .is_none_or(|assets| assets.iter().all(|x| x["id"] != "unused-art"))
    );
    assert!(
        edited["fonts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|font| font["id"] == "alternate" && font["family"] == "Alternate Family")
    );
    // Publish a second transaction so the added font is actually verified on disk.
    let remove_ops = request(
        &root,
        "remove-font",
        json!([{"type":"remove_font", "id":"alternate"}]),
    );
    let removed = project_dir.join("font-removed.json");
    success(edit(&root, &output, &remove_ops, &removed));
    let removed_scene: Value = serde_json::from_slice(&fs::read(removed).unwrap()).unwrap();
    assert!(
        removed_scene["fonts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|font| font["id"] != "alternate")
    );
}

#[test]
fn asset_and_font_mutations_reject_invalid_references_and_paths_without_publication() {
    let root = TestRoot::new();
    let (initial_source, initial_scene, _) = project(&root);
    let project_dir = initial_source.parent().unwrap();
    fs::create_dir_all(project_dir.join("art")).unwrap();
    fs::write(project_dir.join("art/used.svg"), svg("red")).unwrap();
    let layer_id = initial_scene["layers"][0]["id"].as_str().unwrap();
    let setup = request(
        &root,
        "setup-referenced-asset",
        json!([
            {"type":"add_asset","asset":{"id":"referenced-art","path":"art/used.svg","kind":"svg"}},
            {"type":"replace_layer_content","id":layer_id,"content":{"type":"svg","asset":"referenced-art","width":64,"height":64}}
        ]),
    );
    let source = project_dir.join("scene-with-referenced-asset.json");
    success(edit(&root, &initial_source, &setup, &source));
    let original = fs::read(&source).unwrap();
    let scene: Value = serde_json::from_slice(&original).unwrap();
    let font = &scene["fonts"][0];
    let referenced_asset_id = scene["layers"][0]["content"]["asset"].as_str().unwrap();
    let cases = [
        (
            "duplicate-asset",
            json!([{"type":"add_asset","asset":{"id":referenced_asset_id,"path":"unused.svg","kind":"svg"}}]),
        ),
        (
            "missing-asset",
            json!([{"type":"replace_asset","asset":{"id":"missing","path":"unused.svg","kind":"svg"}}]),
        ),
        (
            "unsafe-asset-path",
            json!([{"type":"add_asset","asset":{"id":"unsafe","path":"../outside.svg","kind":"svg"}}]),
        ),
        (
            "missing-font",
            json!([{"type":"replace_font","font":{"id":"missing","path":"unused.ttf","family":"Missing"}}]),
        ),
        (
            "unsafe-font-path",
            json!([{"type":"add_font","font":{"id":"unsafe-font","path":"../outside.ttf","family":"Unsafe"}}]),
        ),
        (
            "remove-referenced-asset",
            json!([{"type":"remove_asset","id":referenced_asset_id}]),
        ),
        (
            "missing-asset-file",
            json!([{"type":"add_asset","asset":{"id":"not-on-disk","path":"missing.svg","kind":"svg"}}]),
        ),
    ];
    for (name, operations) in cases {
        let ops = request(&root, name, operations);
        let output = project_dir.join(format!("{name}-out.json"));
        assert!(
            !edit(&root, &source, &ops, &output).status.success(),
            "accepted {name}"
        );
        assert!(!output.exists(), "published rejected edit {name}");
        assert_eq!(
            fs::read(&source).unwrap(),
            original,
            "changed source for {name}"
        );
    }

    // A font can be added only when its declared local file exists.
    let bad_font = request(
        &root,
        "missing-font-file",
        json!([{"type":"add_font","font":{"id":"not-on-disk","path":"missing.ttf","family":"Missing"}}]),
    );
    let bad_font_output = project_dir.join("missing-font-file-out.json");
    assert!(
        !edit(&root, &source, &bad_font, &bad_font_output)
            .status
            .success()
    );
    assert!(!bad_font_output.exists());
    assert_eq!(fs::read(&source).unwrap(), original);

    // A successful early operation followed by an invalid font replacement remains atomic.
    let rollback = request(
        &root,
        "late-invalid-font",
        json!([
            {"type":"add_asset","asset":{"id":"early","path":"missing.svg","kind":"svg"}},
            {"type":"replace_font","font":{"id":font["id"],"path":"missing.ttf","family":font["family"]}}
        ]),
    );
    let rollback_output = project_dir.join("late-invalid-font-out.json");
    assert!(
        !edit(&root, &source, &rollback, &rollback_output)
            .status
            .success()
    );
    assert!(!rollback_output.exists());
    assert_eq!(fs::read(&source).unwrap(), original);
}

#[test]
fn textured_native_bindings_are_editable_and_invalid_updates_are_atomic() {
    let root = TestRoot::new();
    let project_dir = root.path("textured-project");
    fs::create_dir_all(&project_dir).unwrap();
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/native3d-texture-minification-v1");
    let source = project_dir.join("scene.json");
    let original = fs::read(fixture.join("scene.json")).unwrap();
    fs::write(&source, &original).unwrap();
    fs::copy(fixture.join("pattern.png"), project_dir.join("pattern.png")).unwrap();
    let scene: Value = serde_json::from_slice(&original).unwrap();
    let mut bindings = scene["layers"][0]["content"]["textures"].clone();
    bindings["mesh_uvs"][0]["uv"][0][0] = json!(0.25);
    bindings["materials"][0]["asset"] = json!("alternate");
    let ops = request(
        &root,
        "texture-edit",
        json!([
            {"type":"add_asset", "asset":{"id":"alternate","path":"pattern.png","kind":"png"}},
            {"type":"replace_native_texture_bindings", "id":"textured-panel", "textures":bindings}
        ]),
    );
    let output = project_dir.join("edited.json");
    success(edit(&root, &source, &ops, &output));
    let edited: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
    let actual: rve_scene::texture3d::TextureBindings3d =
        serde_json::from_value(edited["layers"][0]["content"]["textures"].clone()).unwrap();
    let expected: rve_scene::texture3d::TextureBindings3d =
        serde_json::from_value(bindings.clone()).unwrap();
    assert_eq!(actual, expected);
    assert_eq!(fs::read(&source).unwrap(), original);
    success(run(&root, &["validate", output.to_str().unwrap()]));

    // Invalid references and wrong UV counts cannot publish a partially edited scene.
    let mut bad_asset = bindings.clone();
    bad_asset["materials"][0]["asset"] = json!("missing");
    let mut bad_uv = bindings.clone();
    bad_uv["materials"][0]["asset"] = json!("pattern");
    bad_uv["mesh_uvs"][0]["uv"].as_array_mut().unwrap().pop();
    for (name, textures) in [("missing-texture", bad_asset), ("bad-uv-count", bad_uv)] {
        let ops = request(
            &root,
            name,
            json!([
                {"type":"replace_native_texture_bindings", "id":"textured-panel", "textures":textures}
            ]),
        );
        let rejected = project_dir.join(format!("{name}.json"));
        assert!(!edit(&root, &source, &ops, &rejected).status.success());
        assert!(!rejected.exists());
        assert_eq!(fs::read(&source).unwrap(), original);
    }
}

#[test]
fn validate_and_edit_reject_nonopaque_native_texture() {
    let root = TestRoot::new();
    let dir = root.path("opacity-project");
    fs::create_dir_all(&dir).unwrap();
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/native3d-texture-minification-v1");
    let translucent =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/native3d-nonopaque.png");
    let source = dir.join("scene.json");
    let bytes = fs::read(fixture.join("scene.json")).unwrap();
    fs::write(&source, &bytes).unwrap();
    fs::copy(fixture.join("pattern.png"), dir.join("pattern.png")).unwrap();
    fs::copy(&translucent, dir.join("translucent.png")).unwrap();
    let scene: Value = serde_json::from_slice(&bytes).unwrap();
    let mut textures = scene["layers"][0]["content"]["textures"].clone();
    textures["materials"][0]["asset"] = json!("translucent");
    let ops = request(
        &root,
        "translucent-edit",
        json!([
            {"type":"add_asset","asset":{"id":"translucent","path":"translucent.png","kind":"png"}},
            {"type":"replace_native_texture_bindings","id":"textured-panel","textures":textures}
        ]),
    );
    let output = dir.join("edited.json");
    let rejected = edit(&root, &source, &ops, &output);
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("opaque"));
    assert!(!output.exists());
    assert_eq!(fs::read(&source).unwrap(), bytes);
    // A captured transparent file must also fail standalone validation.
    fs::copy(translucent, dir.join("pattern.png")).unwrap();
    let validation = run(&root, &["validate", source.to_str().unwrap()]);
    assert!(!validation.status.success());
    assert!(String::from_utf8_lossy(&validation.stderr).contains("opaque"));
}

#[test]
fn native_texture_validation_covers_masks_and_dormant_compositions_but_not_2d_alpha() {
    let root = TestRoot::new();
    let dir = root.path("scope-project");
    fs::create_dir_all(&dir).unwrap();
    let source_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/native3d-texture-minification-v1");
    let alpha_png =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/native3d-nonopaque.png");
    fs::copy(alpha_png, dir.join("pattern.png")).unwrap();
    let native: Value =
        serde_json::from_slice(&fs::read(source_dir.join("scene.json")).unwrap()).unwrap();
    let mut scene = native.clone();
    scene["layers"][0]["content"] = json!({"type":"image","asset":"pattern","width":4,"height":4});
    let scene_path = dir.join("two-dimensional.json");
    fs::write(&scene_path, serde_json::to_vec(&scene).unwrap()).unwrap();
    // Alpha remains permitted for ordinary 2D imagery and reaches the renderer.
    success(run(&root, &["validate", scene_path.to_str().unwrap()]));
    let preview = dir.join("2d-preview.png");
    success(run(
        &root,
        &[
            "preview",
            scene_path.to_str().unwrap(),
            "--frame",
            "0",
            "--no-cache",
            "--output",
            preview.to_str().unwrap(),
        ],
    ));
    assert!(preview.exists());

    let mut mask_scene = scene.clone();
    mask_scene["layers"][0]["mask"] = json!({"content":native["layers"][0]["content"]});
    let mask_path = dir.join("mask.json");
    fs::write(&mask_path, serde_json::to_vec(&mask_scene).unwrap()).unwrap();
    let result = run(&root, &["validate", mask_path.to_str().unwrap()]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("opaque"));

    // An unused composition is still part of the validated project contract.
    let mut child_scene = scene;
    child_scene["compositions"] = json!([{
        "id":"unused", "width":1920, "height":1080,
        "duration_frames":native["duration_frames"], "background":[0,0,0,0],
        "layers":[native["layers"][0]]
    }]);
    let child_path = dir.join("composition.json");
    fs::write(&child_path, serde_json::to_vec(&child_scene).unwrap()).unwrap();
    let result = run(&root, &["validate", child_path.to_str().unwrap()]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("opaque"));
}

#[test]
fn texture_binding_edits_target_root_masks_and_composition_layers() {
    let root = TestRoot::new();
    let dir = root.path("scope-edits");
    fs::create_dir_all(&dir).unwrap();
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/native3d-texture-minification-v1");
    fs::copy(fixture.join("pattern.png"), dir.join("pattern.png")).unwrap();
    let mut scene: Value =
        serde_json::from_slice(&fs::read(fixture.join("scene.json")).unwrap()).unwrap();
    let native_layer = scene["layers"][0].clone();
    let original_bindings = native_layer["content"]["textures"].clone();
    scene["layers"][0]["mask"] = json!({"content":native_layer["content"]});
    scene["compositions"] = json!([{
        "id":"unused", "width":1920, "height":1080,
        "duration_frames":scene["duration_frames"], "background":[0,0,0,0],
        "layers":[native_layer]
    }]);
    let source = dir.join("scene.json");
    let original = serde_json::to_vec(&scene).unwrap();
    fs::write(&source, &original).unwrap();
    let mut mask_bindings = original_bindings.clone();
    mask_bindings["mesh_uvs"][0]["uv"][0][0] = json!(0.25);
    let mut child_bindings = original_bindings.clone();
    child_bindings["mesh_uvs"][0]["uv"][0][0] = json!(0.75);
    let ops = request(
        &root,
        "scoped",
        json!([
            {"type":"replace_native_texture_bindings","id":"textured-panel","mask":true,"textures":mask_bindings},
            {"type":"replace_native_texture_bindings","id":"textured-panel","composition":"unused","textures":child_bindings}
        ]),
    );
    let output = dir.join("edited.json");
    success(edit(&root, &source, &ops, &output));
    let edited: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
    // Identical local IDs in separate owners must never redirect the edit.
    assert_eq!(
        edited["layers"][0]["content"]["textures"]["mesh_uvs"][0]["uv"][0][0].as_f64(),
        Some(0.0)
    );
    assert_eq!(
        edited["layers"][0]["mask"]["content"]["textures"]["mesh_uvs"][0]["uv"][0][0].as_f64(),
        Some(0.25)
    );
    assert_eq!(
        edited["compositions"][0]["layers"][0]["content"]["textures"]["mesh_uvs"][0]["uv"][0][0]
            .as_f64(),
        Some(0.75)
    );
    assert_eq!(fs::read(&source).unwrap(), original);
    success(run(&root, &["validate", output.to_str().unwrap()]));
    for (name, operation) in [
        (
            "missing-owner",
            json!({"type":"replace_native_texture_bindings","id":"textured-panel","composition":"missing","textures":original_bindings}),
        ),
        (
            "missing-mask",
            json!({"type":"replace_native_texture_bindings","id":"textured-panel","composition":"unused","mask":true,"textures":original_bindings}),
        ),
    ] {
        let ops = request(&root, name, json!([operation]));
        let rejected = dir.join(format!("{name}.json"));
        assert!(!edit(&root, &source, &ops, &rejected).status.success());
        assert!(!rejected.exists());
        assert_eq!(fs::read(&source).unwrap(), original);
    }
}

#[test]
fn material_texture_edit_preserves_uv_and_targets_one_scoped_mask() {
    let root = TestRoot::new();
    let dir = root.path("material-texture");
    fs::create_dir_all(&dir).unwrap();
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/native3d-texture-minification-v1");
    fs::copy(fixture.join("pattern.png"), dir.join("pattern.png")).unwrap();
    let mut scene: Value =
        serde_json::from_slice(&fs::read(fixture.join("scene.json")).unwrap()).unwrap();
    let mut child = scene["layers"][0].clone();
    child["mask"] = json!({"content":child["content"]});
    scene["compositions"] = json!([{"id":"child","width":1920,"height":1080,
        "duration_frames":scene["duration_frames"],"background":[0,0,0,0],"layers":[child]}]);
    let original_uv = scene["layers"][0]["content"]["textures"]["mesh_uvs"].clone();
    let source = dir.join("scene.json");
    let original = serde_json::to_vec(&scene).unwrap();
    fs::write(&source, &original).unwrap();
    let ops = request(
        &root,
        "material",
        json!([
            {"type":"add_asset","asset":{"id":"alternate","path":"pattern.png","kind":"png"}},
            {"type":"set_native_material_texture","id":"textured-panel","composition":"child","mask":true,"material":"surface","asset":"alternate"}
        ]),
    );
    let output = dir.join("edited.json");
    success(edit(&root, &source, &ops, &output));
    let edited: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
    let root_tex = &edited["layers"][0]["content"]["textures"];
    let child_tex = &edited["compositions"][0]["layers"][0]["content"]["textures"];
    let mask_tex = &edited["compositions"][0]["layers"][0]["mask"]["content"]["textures"];
    assert_eq!(root_tex["materials"][0]["asset"], "pattern");
    assert_eq!(child_tex["materials"][0]["asset"], "pattern");
    assert_eq!(mask_tex["materials"][0]["asset"], "alternate");
    let actual_uv: Vec<rve_scene::texture3d::MeshUvBinding3d> =
        serde_json::from_value(mask_tex["mesh_uvs"].clone()).unwrap();
    let expected_uv: Vec<rve_scene::texture3d::MeshUvBinding3d> =
        serde_json::from_value(original_uv).unwrap();
    assert_eq!(actual_uv, expected_uv);
    assert_eq!(fs::read(&source).unwrap(), original);
    success(run(&root, &["validate", output.to_str().unwrap()]));
    // Missing materials and missing assets must not publish a partial scene.
    for (name, material, asset) in [
        ("bad-material", "missing", "pattern"),
        ("bad-asset", "surface", "missing"),
    ] {
        let ops = request(
            &root,
            name,
            json!([{"type":"set_native_material_texture","id":"textured-panel","material":material,"asset":asset}]),
        );
        let rejected = dir.join(format!("{name}.json"));
        assert!(!edit(&root, &source, &ops, &rejected).status.success());
        assert!(!rejected.exists());
        assert_eq!(fs::read(&source).unwrap(), original);
    }
}
