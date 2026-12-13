//! Opt-in capture retains exactly the admitted scene and existing asset snapshots.

use rve_project::Project;
use rve_scene::ResourceLimits;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);
const FONT: &[u8] = include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf");
const SCENE: &[u8] = br#"{
  "schema_version": 23, "name": "wire identity", "width": 32, "height": 32,
  "fps": {"numerator": 30, "denominator": 1}, "duration_frames": 2,
  "background": [0.0000000000000000001, 0, 0, 1],
  "fonts": [{"id":"font", "path":"font.ttf", "family":"Noto Sans"}],
  "layers": []
}
"#;

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        // Keep all test inputs and temporary engine state on the workspace volume.
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "scene-snapshot-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("scene.json"), SCENE).unwrap();
        fs::write(root.join("font.ttf"), FONT).unwrap();
        Self(root)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn snapshot_is_the_exact_parsed_wire_and_survives_source_mutation() {
    let fixture = Fixture::new();
    let scene_path = fixture.0.join("scene.json");
    let (project, snapshot) = Project::open_with_scene_snapshot(
        &scene_path,
        &ResourceLimits::default(),
        SCENE.len() as u64,
    )
    .unwrap();
    assert_eq!(snapshot, SCENE);
    assert_eq!(
        rve_scene::parse_scene_bytes(&snapshot).unwrap(),
        project.scene
    );
    assert_eq!(project.render_inputs.font_bytes["font"].as_ref(), FONT);
    // Optional capture must preserve ordinary project identity.
    assert_eq!(
        Project::open(&scene_path).unwrap().content_hash,
        project.content_hash
    );
    let original_hash = project.content_hash.clone();
    fs::write(&scene_path, b"not JSON").unwrap();
    fs::write(fixture.0.join("font.ttf"), b"changed").unwrap();
    assert_eq!(snapshot, SCENE);
    assert_eq!(project.render_inputs.font_bytes["font"].as_ref(), FONT);
    assert_eq!(project.content_hash, original_hash);
    assert!(Project::open(&scene_path).is_err());
}

#[test]
fn scene_and_opt_in_budgets_both_limit_before_capture() {
    let fixture = Fixture::new();
    let scene_path = fixture.0.join("scene.json");
    let mut limits = ResourceLimits::default();
    assert!(
        Project::open_with_scene_snapshot(&scene_path, &limits, SCENE.len() as u64 - 1).is_err()
    );
    assert!(Project::open_with_scene_snapshot(&scene_path, &limits, 0).is_err());
    limits.max_scene_bytes = SCENE.len() as u64 - 1;
    assert!(Project::open_with_scene_snapshot(&scene_path, &limits, u64::MAX).is_err());
    // Existing non-capture loading remains available under its existing default limits.
    assert!(Project::open(&scene_path).is_ok());
}
