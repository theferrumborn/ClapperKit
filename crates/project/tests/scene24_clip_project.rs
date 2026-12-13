//! Scene24 clip projects capture bounded source bytes but render fails closed.
use rve_project::Project;
#[cfg(not(feature = "clip-decode"))]
use rve_render::{Backend, RenderError, Renderer};
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/skill-audio-current-v1/project-sync/video.mp4")
}

fn clip_scene() -> Value {
    json!({
        "schema_version": 24,
        "name": "clip-project",
        "width": 320,
        "height": 180,
        "fps": {"numerator": 30, "denominator": 1},
        "duration_frames": 10,
        "background": [0.0, 0.0, 0.0, 1.0],
        "fonts": [],
        "assets": [{"id": "clip", "path": "clips/a.mp4", "kind": "clip"}],
        "layers": [{
            "id": "video",
            "content": {
                "type": "video_clip",
                "asset": "clip",
                "width": 320.0,
                "height": 180.0,
                "source_fps": {"numerator": 30000, "denominator": 1001},
                "source_start_frame": 0,
                "source_frames": 150
            },
            "color": [1.0, 1.0, 1.0, 1.0]
        }]
    })
}

#[cfg(not(feature = "clip-decode"))]
fn open_project() -> (Project, PathBuf) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "scene24-clip-project-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("clips")).unwrap();
    fs::copy(fixture(), root.join("clips/a.mp4")).unwrap();
    fs::write(
        root.join("scene.json"),
        serde_json::to_vec(&clip_scene()).unwrap(),
    )
    .unwrap();
    let project = Project::open(&root.join("scene.json")).unwrap();
    (project, root)
}

#[cfg(not(feature = "clip-decode"))]
#[test]
fn clip_project_captures_declared_bytes_and_render_fails_closed() {
    let (project, root) = open_project();
    assert_eq!(project.scene.schema_version, 24);
    assert_eq!(project.scene.assets.len(), 1);
    let (captured_id, captured_hash) = project.media_asset_hashes.first().unwrap();
    assert_eq!(captured_id, "clip");
    let source = fs::read(root.join("clips/a.mp4")).unwrap();
    assert_eq!(*captured_hash, blake3::hash(&source).to_hex().to_string());
    assert!(!project.content_hash.is_empty());
    rve_project::validate(&project.scene).unwrap();

    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let error = renderer.render(&project.scene, 0).unwrap_err();
    match error {
        RenderError::UnsupportedContent(message) => {
            assert!(message.contains("video clip decoding is not enabled"));
        }
        other => panic!("unexpected clip render error: {other:?}"),
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn older_scene_version_rejects_clip_asset_at_open() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "scene24-clip-reject-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("clips")).unwrap();
    fs::copy(fixture(), root.join("clips/a.mp4")).unwrap();
    let mut legacy = clip_scene();
    legacy["schema_version"] = json!(23);
    fs::write(
        root.join("scene.json"),
        serde_json::to_vec(&legacy).unwrap(),
    )
    .unwrap();
    let error = Project::open(&root.join("scene.json")).unwrap_err();
    assert!(
        error.to_string().contains("clip assets require schema v24"),
        "{error}"
    );
    fs::remove_dir_all(root).unwrap();
}
