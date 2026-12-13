//! The managed-instance CLI preserves unrelated Scene22/23 native content.
use rve_project::{
    Project,
    style::{
        RecipeBuild, RecipeDefinition, RecipeRequest, RecipeSourceEnvelope, RecipeSourceStore,
        compile_managed_scene, verify_managed_instance,
    },
};
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);
struct Sandbox(PathBuf);
impl Sandbox {
    fn new() -> Self {
        // Project files, CLI scratch, and process caches stay on the workspace SSD.
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "managed-instance-scene22-{}-{}",
                std::process::id(),
                NEXT_ROOT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(root.join("assets/fonts")).unwrap();
        fs::create_dir_all(root.join("tmp")).unwrap();
        fs::create_dir_all(root.join("cache")).unwrap();
        Self(root)
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    fn invoke(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(args)
            .env("TMPDIR", self.path("tmp"))
            .env("XDG_CACHE_HOME", self.path("cache"))
            .output()
            .unwrap()
    }
    fn success(&self, args: &[&str]) -> Value {
        let out = self.invoke(args);
        assert!(
            out.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
}
impl Drop for Sandbox {
    fn drop(&mut self) {
        // Cleanup is restricted to this test's unique project directory.
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn recipe() -> RecipeBuild {
    let definition: RecipeDefinition =
        serde_json::from_slice(include_bytes!("../../../presets/recipes/held-ink-v1.json"))
            .unwrap();
    let mut request: RecipeRequest = serde_json::from_slice(include_bytes!(
        "../../../examples/held-ink-recipes/harbor.request.json"
    ))
    .unwrap();
    request.instance_id = "overlay".into();
    RecipeBuild {
        definition,
        request,
        timing: None,
        liquid_timing: None,
        liquid_timing_v2: None,
        boil: None,
    }
}
fn host(build: &RecipeBuild) -> rve_scene::Scene {
    let source = RecipeSourceEnvelope::compiler1(build.clone());
    let source_hash = blake3::hash(&serde_json::to_vec(&source).unwrap())
        .to_hex()
        .to_string();
    let mut host = compile_managed_scene(&source, &source_hash).unwrap();
    host.schema_version = 22;
    host.authoring = None;
    host.authoring_instances.clear();
    host.layers.clear();
    host.compositions.clear();
    let mut native: Value = serde_json::from_slice(include_bytes!(
        "../../../examples/native3d-orbit/scene.json"
    ))
    .unwrap();
    native["schema_version"] = json!(22);
    native["layers"][0]["content"]["scene"]["meshes"][0]["source"] = json!({
        "type":"skinned_indexed",
        "vertices":[
            {"position":[-0.5,-0.5,0],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[0.5,-0.5,0],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[0,0.5,0],"normal":[0,0,1],"color":[1,1,1,1]}
        ],"triangles":[[0,1,2]],"skin":{
            "joints":[{"parent":null,
                "transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
                "animations":{"translation":[{"axis":"x","keyframes":[{"frame":0,"value":0},{"frame":299,"value":0.25}]}],"scale":[],"rotation":[]},
                "inverse_bind":[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]}],
            "influences":[
                {"joints":[0,65535,65535,65535],"weights":[1,0,0,0]},
                {"joints":[0,65535,65535,65535],"weights":[1,0,0,0]},
                {"joints":[0,65535,65535,65535],"weights":[1,0,0,0]}]
        }
    });
    let native = rve_scene::parse_scene_bytes(&serde_json::to_vec(&native).unwrap()).unwrap();
    host.layers.push(native.layers[0].clone());
    host.validate().unwrap();
    host
}
fn verify_stored(root: &Sandbox, project: &Project) {
    // The CLI has no separate instance verify command; verify its stored immutable source here.
    let receipt = &project.scene.authoring_instances[0];
    let store = RecipeSourceStore::open_existing(&root.0).unwrap().unwrap();
    let source = store.load_envelope(&receipt.storage_hash).unwrap().unwrap();
    verify_managed_instance(&project.scene, "overlay", &source, &receipt.storage_hash).unwrap();
}

#[test]
fn cli_managed_nonaudio_edit_rejected_before_missing_source_store() {
    let root = Sandbox::new();
    fs::write(
        root.path("assets/fonts/NotoSans-Regular.ttf"),
        include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let build = recipe();
    let source = RecipeSourceEnvelope::compiler1(build.clone());
    let digest = blake3::hash(&serde_json::to_vec(&source).unwrap())
        .to_hex()
        .to_string();
    // Construct a valid managed scene without creating its source store.
    let managed =
        rve_project::style::attach_managed_instance(&host(&build), &source, &digest).unwrap();
    let scene = root.path("scene.json");
    fs::write(&scene, serde_json::to_vec(&managed).unwrap()).unwrap();
    let ops = root.path("edit.json");
    fs::write(
        &ops,
        serde_json::to_vec(&json!({"version":1,"operations":[{
        "type":"set_duration", "duration_frames":managed.duration_frames}]}))
        .unwrap(),
    )
    .unwrap();
    let output = root.path("rejected.json");
    let outcome = root.invoke(&[
        "edit",
        scene.to_str().unwrap(),
        "--ops",
        ops.to_str().unwrap(),
        "--output",
        output.to_str().unwrap(),
    ]);
    assert!(!outcome.status.success());
    assert!(String::from_utf8_lossy(&outcome.stderr).contains("only verified root audio edits"));
    assert!(!output.exists());
}

#[test]
fn cli_edits_scene23_audio_preserving_texture_and_rejecting_owned_tampering() {
    use rve_project::scene_edit::{apply_audio_edits_with_instance_sources, parse_edit_request};
    let root = Sandbox::new();
    fs::write(
        root.path("assets/fonts/NotoSans-Regular.ttf"),
        include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    fs::write(
        root.path("pattern.png"),
        include_bytes!("../../../examples/native3d-textured/pattern.png"),
    )
    .unwrap();
    let build = recipe();
    let scene22 = root.path("scene22.json");
    fs::write(&scene22, serde_json::to_vec(&host(&build)).unwrap()).unwrap();
    let recipe_path = root.path("recipe.json");
    fs::write(&recipe_path, serde_json::to_vec(&build).unwrap()).unwrap();
    let original = Project::open(&scene22).unwrap();
    root.success(&[
        "styles",
        "instance",
        "attach",
        scene22.to_str().unwrap(),
        "--expected-hash",
        &original.content_hash,
        "--recipe",
        recipe_path.to_str().unwrap(),
    ]);
    // Supply an already authored Scene23 host; this is not a managed migration
    // command and grants no Scene23 instance attachment/recomposition support.
    let mut host23 = Project::open(&scene22).unwrap().scene;
    host23.schema_version = 23;
    let textured = rve_scene::parse_scene_bytes(include_bytes!(
        "../../../examples/native3d-textured/scene23-fixture.json"
    ))
    .unwrap();
    host23.assets.extend(textured.assets);
    host23.layers.extend(textured.layers);
    host23.validate().unwrap();
    let scene = root.path("scene23.json");
    let input_bytes = serde_json::to_vec(&host23).unwrap();
    fs::write(&scene, &input_bytes).unwrap();
    let before = Project::open(&scene).unwrap();
    let texture_bytes = fs::read(root.path("pattern.png")).unwrap();
    let sources_before = {
        let store = RecipeSourceStore::open_existing(&root.0).unwrap().unwrap();
        before
            .scene
            .authoring_instances
            .iter()
            .map(|receipt| {
                let source = store.load_envelope(&receipt.storage_hash).unwrap().unwrap();
                (source, receipt.storage_hash.clone())
            })
            .collect::<Vec<_>>()
    };
    let request_bytes = serde_json::to_vec(&json!({"version":1,"operations":[{
        "type":"replace_audio", "audio":{"sample_rate":48000,"channels":2,
        "assets":[],"tracks":[],"word_cues":[]}}]}))
    .unwrap();
    let ops = root.path("audio-edit.json");
    fs::write(&ops, &request_bytes).unwrap();
    let output = root.path("scene23-with-audio.json");
    root.success(&[
        "edit",
        scene.to_str().unwrap(),
        "--ops",
        ops.to_str().unwrap(),
        "--output",
        output.to_str().unwrap(),
    ]);
    let edited = Project::open(&output).unwrap();
    assert_eq!(edited.scene.schema_version, 23);
    assert!(edited.scene.audio.is_some());
    assert_eq!(
        edited.scene.authoring_instances,
        before.scene.authoring_instances
    );
    assert_eq!(edited.scene.layers, before.scene.layers);
    assert_eq!(edited.scene.compositions, before.scene.compositions);
    assert_eq!(edited.scene.assets, before.scene.assets);
    assert!(matches!(
        edited.scene.layers.last().unwrap().content,
        rve_scene::Content::Scene3dTextured { .. }
    ));
    assert_eq!(fs::read(&scene).unwrap(), input_bytes);
    assert_eq!(fs::read(root.path("pattern.png")).unwrap(), texture_bytes);
    let sources_after = {
        let store = RecipeSourceStore::open_existing(&root.0).unwrap().unwrap();
        edited
            .scene
            .authoring_instances
            .iter()
            .map(|receipt| {
                let source = store.load_envelope(&receipt.storage_hash).unwrap().unwrap();
                (source, receipt.storage_hash.clone())
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        serde_json::to_vec(&sources_before).unwrap(),
        serde_json::to_vec(&sources_after).unwrap()
    );
    // Reapply the same audio timeline with reloaded immutable sources. This
    // performs strict source hashing and both ownership checks for Scene23.
    let request = parse_edit_request(&request_bytes).unwrap();
    let reverified =
        apply_audio_edits_with_instance_sources(&edited.scene, &request, &sources_after).unwrap();
    assert_eq!(
        serde_json::to_vec(&reverified).unwrap(),
        serde_json::to_vec(&edited.scene).unwrap()
    );

    // A validly encoded scene with modified owned content must publish no result.
    let mut bad = before.scene.clone();
    let owner_id = bad.authoring_instances[0].owner_layer_id.clone();
    bad.layers
        .iter_mut()
        .find(|layer| layer.id == owner_id)
        .unwrap()
        .transform
        .x += 1.0;
    bad.validate().unwrap();
    let bad_scene = root.path("tampered.scene.json");
    let bad_bytes = serde_json::to_vec(&bad).unwrap();
    fs::write(&bad_scene, &bad_bytes).unwrap();
    let rejected = root.path("tampered-output.json");
    let outcome = root.invoke(&[
        "edit",
        bad_scene.to_str().unwrap(),
        "--ops",
        ops.to_str().unwrap(),
        "--output",
        rejected.to_str().unwrap(),
    ]);
    assert!(!outcome.status.success());
    assert!(String::from_utf8_lossy(&outcome.stderr).contains("owned layer changed"));
    assert!(!rejected.exists());
    assert_eq!(fs::read(&bad_scene).unwrap(), bad_bytes);
}

#[test]
fn cli_edits_unowned_audio_only_after_verifying_instance_sources() {
    let root = Sandbox::new();
    fs::write(
        root.path("assets/fonts/NotoSans-Regular.ttf"),
        include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let build = recipe();
    let scene = root.path("scene.json");
    fs::write(&scene, serde_json::to_vec(&host(&build)).unwrap()).unwrap();
    let recipe_path = root.path("recipe.json");
    fs::write(&recipe_path, serde_json::to_vec(&build).unwrap()).unwrap();
    let original = Project::open(&scene).unwrap();
    root.success(&[
        "styles",
        "instance",
        "attach",
        scene.to_str().unwrap(),
        "--expected-hash",
        &original.content_hash,
        "--recipe",
        recipe_path.to_str().unwrap(),
    ]);
    let before = Project::open(&scene).unwrap();
    verify_stored(&root, &before);
    let ops = root.path("audio-edit.json");
    fs::write(
        &ops,
        serde_json::to_vec(&json!({"version":1,"operations":[{
        "type":"replace_audio", "audio":{"sample_rate":48000,"channels":2,
        "assets":[],"tracks":[],"word_cues":[]}}]}))
        .unwrap(),
    )
    .unwrap();
    let output = root.path("with-audio.json");
    root.success(&[
        "edit",
        scene.to_str().unwrap(),
        "--ops",
        ops.to_str().unwrap(),
        "--output",
        output.to_str().unwrap(),
    ]);
    let edited = Project::open(&output).unwrap();
    assert!(edited.scene.audio.is_some());
    assert_eq!(
        edited.scene.authoring_instances,
        before.scene.authoring_instances
    );
    verify_stored(&root, &edited);
    assert!(Project::open(&scene).unwrap().scene.audio.is_none());
    // Unrelated generic edits still cannot bypass managed ownership.
    fs::write(
        &ops,
        serde_json::to_vec(&json!({"version":1,"operations":[{
        "type":"set_duration", "duration_frames":before.scene.duration_frames}]}))
        .unwrap(),
    )
    .unwrap();
    let rejected = root.path("rejected.json");
    let outcome = root.invoke(&[
        "edit",
        scene.to_str().unwrap(),
        "--ops",
        ops.to_str().unwrap(),
        "--output",
        rejected.to_str().unwrap(),
    ]);
    assert!(!outcome.status.success());
    assert!(!rejected.exists());
}

#[test]
fn cli_scene22_attach_recompose_and_detach_preserve_unrelated_skin_and_reject_bad_source() {
    let root = Sandbox::new();
    fs::write(
        root.path("assets/fonts/NotoSans-Regular.ttf"),
        include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let mut build = recipe();
    let scene = root.path("scene.json");
    fs::write(&scene, serde_json::to_vec(&host(&build)).unwrap()).unwrap();
    let recipe_path = root.path("recipe.json");
    fs::write(&recipe_path, serde_json::to_vec(&build).unwrap()).unwrap();
    let scene_arg = scene.to_str().unwrap();
    let recipe_arg = recipe_path.to_str().unwrap();
    let original = Project::open(&scene).unwrap();
    let native_bytes = serde_json::to_vec(&original.scene.layers[0]).unwrap();
    let inspected = root.success(&["inspect", scene_arg]);
    assert_eq!(inspected["content_hash"], original.content_hash);
    let attached = root.success(&[
        "styles",
        "instance",
        "attach",
        scene_arg,
        "--expected-hash",
        &original.content_hash,
        "--recipe",
        recipe_arg,
    ]);
    let attached_project = Project::open(&scene).unwrap();
    assert_eq!(attached_project.scene.schema_version, 22);
    assert_eq!(attached_project.scene.authoring_instances.len(), 1);
    assert_eq!(
        serde_json::to_vec(&attached_project.scene.layers[0]).unwrap(),
        native_bytes
    );
    verify_stored(&root, &attached_project);

    // A mismatching requested source instance and stale optimistic hash must not publish edits.
    let attached_bytes = fs::read(&scene).unwrap();
    let attached_hash = attached["content_hash"].as_str().unwrap();
    let mut wrong = build.clone();
    wrong.request.instance_id = "different-instance".into();
    fs::write(&recipe_path, serde_json::to_vec(&wrong).unwrap()).unwrap();
    assert!(
        !root
            .invoke(&[
                "styles",
                "instance",
                "compose",
                scene_arg,
                "--expected-hash",
                attached_hash,
                "--instance",
                "overlay",
                "--recipe",
                recipe_arg
            ])
            .status
            .success()
    );
    assert_eq!(fs::read(&scene).unwrap(), attached_bytes);
    fs::write(&recipe_path, serde_json::to_vec(&build).unwrap()).unwrap();
    assert!(
        !root
            .invoke(&[
                "styles",
                "instance",
                "compose",
                scene_arg,
                "--expected-hash",
                &original.content_hash,
                "--instance",
                "overlay",
                "--recipe",
                recipe_arg
            ])
            .status
            .success()
    );
    assert_eq!(fs::read(&scene).unwrap(), attached_bytes);

    build
        .request
        .content
        .text
        .insert("title".into(), "RECOMPOSED OVERLAY".into());
    fs::write(&recipe_path, serde_json::to_vec(&build).unwrap()).unwrap();
    let composed = root.success(&[
        "styles",
        "instance",
        "compose",
        scene_arg,
        "--expected-hash",
        attached_hash,
        "--instance",
        "overlay",
        "--recipe",
        recipe_arg,
    ]);
    let recomposed = Project::open(&scene).unwrap();
    assert_eq!(
        serde_json::to_vec(&recomposed.scene.layers[0]).unwrap(),
        native_bytes
    );
    assert_ne!(
        recomposed.scene.authoring_instances,
        attached_project.scene.authoring_instances
    );
    verify_stored(&root, &recomposed);
    assert_eq!(
        root.success(&["inspect", scene_arg])["content_hash"],
        composed["content_hash"]
    );

    // Detach retains all visual geometry even when its stored recipe has been removed.
    let storage_hash = recomposed.scene.authoring_instances[0].storage_hash.clone();
    fs::remove_file(root.path(&format!(".rve/recipes/{storage_hash}.json"))).unwrap();
    root.success(&[
        "styles",
        "instance",
        "detach",
        scene_arg,
        "--expected-hash",
        composed["content_hash"].as_str().unwrap(),
        "--instance",
        "overlay",
    ]);
    let detached = Project::open(&scene).unwrap();
    assert!(detached.scene.authoring_instances.is_empty());
    assert_eq!(detached.scene.layers, recomposed.scene.layers);
    assert_eq!(detached.scene.compositions, recomposed.scene.compositions);
    assert_eq!(
        serde_json::to_vec(&detached.scene.layers[0]).unwrap(),
        native_bytes
    );
}
