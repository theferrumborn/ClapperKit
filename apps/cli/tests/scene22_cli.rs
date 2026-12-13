//! Scene22 skinning must work through the shipped CLI, not only private helpers.
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

struct TestRoot(PathBuf);

impl TestRoot {
    fn new() -> Self {
        // Keep project files, preview outputs, scratch and caches on the KIOXIA checkout.
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "scene22-cli-{}-{}",
                std::process::id(),
                NEXT_ROOT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(path.join("tmp")).unwrap();
        fs::create_dir_all(path.join("cache")).unwrap();
        Self(path)
    }

    fn path(&self, child: &str) -> PathBuf {
        self.0.join(child)
    }
}

impl Drop for TestRoot {
    fn drop(&mut self) {
        // Remove only the test's uniquely named directory.
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(root: &TestRoot, args: &[&str]) -> Output {
    // Child CLI scratch and caches remain beside the test project.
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

fn scene22_with_animated_triangle() -> Value {
    // Reuse a validated scene and replace its content with one isolated animated mesh.
    let mut document: Value = serde_json::from_slice(include_bytes!(
        "../../../examples/native3d-orbit/scene.json"
    ))
    .unwrap();
    document["schema_version"] = json!(22);
    let native = &mut document["layers"][0]["content"]["scene"];
    native["meshes"] = json!([{
        "id":"skin",
        "source":{
            "type":"skinned_indexed",
            "vertices":[
                {"position":[-0.6,-0.6,0.0],"normal":[0,0,1],"color":[1,1,1,1]},
                {"position":[0.6,-0.6,0.0],"normal":[0,0,1],"color":[1,1,1,1]},
                {"position":[0.0,0.6,0.0],"normal":[0,0,1],"color":[1,1,1,1]}
            ],
            "triangles":[[0,1,2]],
            "skin":{
                "joints":[{
                    "parent":null,
                    "transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
                    "animations":{"translation":[{"axis":"x","keyframes":[
                        {"frame":0,"value":0.0,"easing":{"type":"linear"}},
                        {"frame":1,"value":1.0,"easing":{"type":"linear"}}
                    ]}],"scale":[],"rotation":[]},
                    "inverse_bind":[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]
                }],
                "influences":[
                    {"joints":[0,0,0,0],"weights":[1,0,0,0]},
                    {"joints":[0,0,0,0],"weights":[1,0,0,0]},
                    {"joints":[0,0,0,0],"weights":[1,0,0,0]}
                ]
            }
        }
    }]);
    // Keep the original fixed camera and lighting, but remove other moving objects.
    native["materials"] = json!([{
        "id":"mat","base_rgba":[0.95,0.25,0.16,1],"alpha":{"type":"opaque"},
        "diffuse":0.9,"specular_rgb":[0.1,0.1,0.1],"shininess":16,"cull":"none"
    }]);
    native["objects"] = json!([{
        "id":"actor","mesh":"skin","material":"mat",
        "transform":{"translation":[0,0,-4],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
        "animations":{"translation":[],"scale":[],"rotation":[]},
        "casts_shadow":false,"receives_shadow":false
    }]);
    native["lights"] = json!([]);
    document
}

#[test]
fn validate_and_preview_scene22_animated_skinned_geometry() {
    let root = TestRoot::new();
    let project = root.path("project");
    fs::create_dir_all(&project).unwrap();
    let scene = project.join("scene.json");
    fs::write(
        &scene,
        serde_json::to_vec(&scene22_with_animated_triangle()).unwrap(),
    )
    .unwrap();

    let validated = success(run(&root, &["validate", scene.to_str().unwrap()]));
    assert_eq!(validated["schema_version"], 22);
    let frame_zero = project.join("skin-frame-0.png");
    let frame_one = project.join("skin-frame-1.png");
    let preview_zero = success(run(
        &root,
        &[
            "preview",
            scene.to_str().unwrap(),
            "--frame",
            "0",
            "--output",
            frame_zero.to_str().unwrap(),
            "--no-cache",
        ],
    ));
    let preview_one = success(run(
        &root,
        &[
            "preview",
            scene.to_str().unwrap(),
            "--frame",
            "1",
            "--output",
            frame_one.to_str().unwrap(),
            "--no-cache",
        ],
    ));
    assert_eq!(preview_zero["frame"], 0);
    assert_eq!(preview_one["frame"], 1);
    assert_eq!(preview_zero["width"], 320);
    assert_eq!(preview_one["height"], 180);
    let frame_zero = fs::read(frame_zero).unwrap();
    let frame_one = fs::read(frame_one).unwrap();
    assert!(frame_zero.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert!(frame_one.starts_with(b"\x89PNG\r\n\x1a\n"));
    // The only moving scene element is the joint-driven triangle, so changed pixels prove CLI skinning.
    assert_ne!(frame_zero, frame_one);
}

#[test]
fn default_cli_migration_advances_a_legacy_scene_to_current_schema() {
    let root = TestRoot::new();
    let project = root.path("migration-project");
    fs::create_dir_all(&project).unwrap();
    let scene = project.join("scene.json");
    let output = project.join("scene-migrated.json");
    let mut legacy: Value = serde_json::from_slice(include_bytes!(
        "../../../examples/native3d-orbit/scene.json"
    ))
    .unwrap();
    legacy["schema_version"] = json!(21);
    fs::write(&scene, serde_json::to_vec(&legacy).unwrap()).unwrap();

    success(run(
        &root,
        &[
            "migrate",
            scene.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ],
    ));
    let migrated = rve_scene::parse_scene_bytes(&fs::read(output).unwrap()).unwrap();
    assert_eq!(migrated.schema_version, rve_scene::SCHEMA_VERSION);
    assert_eq!(migrated.name, legacy["name"].as_str().unwrap());
}
