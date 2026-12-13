//! Camera orbit editing must preserve Scene23 texture bindings and captured assets.
use rve_scene::Content;
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "cli-orbit-scene23-{}-{}",
                std::process::id(),
                NEXT_ROOT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(path.join("tmp")).unwrap();
        fs::create_dir_all(path.join("cache")).unwrap();
        Self(path)
    }
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(args)
            .current_dir(&self.0)
            .env("TMPDIR", self.0.join("tmp"))
            .env("XDG_CACHE_HOME", self.0.join("cache"))
            .output()
            .unwrap()
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        // Only this test's unique SSD-local project is removed.
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn success(output: Output) -> Value {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn camera_orbit_edits_textured_native_layer_without_changing_bindings() {
    let root = Root::new();
    let mut wire: Value = serde_json::from_slice(include_bytes!(
        "../../../examples/native3d-textured/scene23-fixture.json"
    ))
    .unwrap();
    // A longer editable clock admits camera keys; no video rendering is performed.
    wire["duration_frames"] = json!(300);
    let source_bytes = serde_json::to_vec_pretty(&wire).unwrap();
    fs::write(root.0.join("scene.json"), &source_bytes).unwrap();
    let texture_bytes = include_bytes!("../../../examples/native3d-textured/pattern.png");
    fs::write(root.0.join("pattern.png"), texture_bytes).unwrap();
    fs::write(
        root.0.join("orbit.json"),
        serde_json::to_vec(&json!({
            "version":1,"center":[0,0,-4],"radius":4,"height":1,
            "start_yaw_degrees":0,"end_yaw_degrees":180,
            "start_frame":0,"end_frame":299,"segments":8
        }))
        .unwrap(),
    )
    .unwrap();
    let layer = wire["layers"][0]["id"].as_str().unwrap();
    let report = success(root.run(&[
        "camera-orbit",
        "scene.json",
        "--layer",
        layer,
        "--spec",
        "orbit.json",
        "--output",
        "orbit-ops.json",
    ]));
    assert_eq!(report["key_count"], 9);
    success(root.run(&[
        "edit",
        "scene.json",
        "--ops",
        "orbit-ops.json",
        "--output",
        "edited.json",
    ]));
    let source = rve_scene::parse_scene_bytes(&source_bytes).unwrap();
    let mut edited =
        rve_scene::parse_scene_bytes(&fs::read(root.0.join("edited.json")).unwrap()).unwrap();
    edited.validate().unwrap();
    let Content::Scene3dTextured {
        scene: original,
        textures,
    } = &source.layers[0].content
    else {
        panic!("textured fixture required")
    };
    let Content::Scene3dTextured {
        scene: changed,
        textures: changed_textures,
    } = &mut edited.layers[0].content
    else {
        panic!("orbit must preserve textured content")
    };
    assert_eq!(changed_textures.as_ref(), textures.as_ref());
    assert_ne!(changed.camera, original.camera);
    assert_eq!(changed.camera.animations.rotation.len(), 9);
    // Normalize only the intentional edit to verify every other scene value survives.
    std::sync::Arc::make_mut(changed).camera = original.camera.clone();
    assert_eq!(edited, source);
    assert_eq!(fs::read(root.0.join("scene.json")).unwrap(), source_bytes);
    assert_eq!(fs::read(root.0.join("pattern.png")).unwrap(), texture_bytes);
}
