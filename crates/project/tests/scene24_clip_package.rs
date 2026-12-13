//! Scene24 clip bytes participate in the declared project package.
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

use rve_project::{
    Project,
    project_package::{capture_declared_inputs, restore_declared_inputs, verify_declared_inputs},
};
#[cfg(feature = "clip-decode")]
use rve_render::{Backend, Renderer};
use rve_scene::ResourceLimits;

static NEXT: AtomicU64 = AtomicU64::new(0);

fn evidence_path(relative: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("fixtures")
        .join(relative)
}

#[test]
fn declared_package_retains_the_clip_source_bytes_and_scene24_payload() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "scene24-clip-package-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("clips")).unwrap();
    let source = evidence_path("skill-audio-current-v1/project-sync/video.mp4");
    fs::copy(&source, root.join("clips/a.mp4")).unwrap();
    let scene = root.join("scene.json");
    fs::write(
        &scene,
        serde_json::to_vec(&serde_json::json!({
            "schema_version": 24,
            "name": "clip-package",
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
        }))
        .unwrap(),
    )
    .unwrap();
    let archive = root.join("clip.rvepack");
    capture_declared_inputs(
        &scene,
        &archive,
        &ResourceLimits::default(),
        5_000_000,
        || false,
    )
    .unwrap();

    let bytes = fs::read(&archive).unwrap();
    let length = u64::from_le_bytes(bytes[8..16].try_into().unwrap()) as usize;
    let manifest: serde_json::Value = serde_json::from_slice(&bytes[16..16 + length]).unwrap();
    let mut offset = 16 + length;
    let scene_length = manifest["scene_bytes"].as_u64().unwrap() as usize;
    let scene_payload = &bytes[offset..offset + scene_length];
    offset += scene_length;
    let packaged_scene: serde_json::Value = serde_json::from_slice(scene_payload).unwrap();
    assert_eq!(packaged_scene["schema_version"], 24);
    assert_eq!(
        packaged_scene["assets"][0]["kind"], "clip",
        "the package scene retains the clip declaration"
    );

    let mut found = false;
    for entry in manifest["inputs"].as_array().unwrap() {
        let length = entry["bytes"].as_u64().unwrap() as usize;
        let payload = &bytes[offset..offset + length];
        offset += length;
        if entry["path"] == "clips/a.mp4" {
            found = true;
            assert_eq!(payload, fs::read(&source).unwrap());
            assert_eq!(entry["blake3"], blake3::hash(payload).to_hex().to_string());
        }
    }
    assert!(found, "declared package must contain the clip source");
    assert_eq!(offset, bytes.len());

    let report =
        verify_declared_inputs(&archive, &ResourceLimits::default(), 5_000_000, || false).unwrap();
    assert_eq!(report.inputs, 1);
    let restored = root.join("restored");
    restore_declared_inputs(
        &archive,
        &restored,
        &ResourceLimits::default(),
        5_000_000,
        || false,
    )
    .unwrap();
    assert_eq!(
        fs::read(restored.join("scene.json")).unwrap(),
        fs::read(&scene).unwrap()
    );
    assert_eq!(
        fs::read(restored.join("clips/a.mp4")).unwrap(),
        fs::read(&source).unwrap()
    );
    let restored_scene_path = restored.join("scene.json");
    assert!(Project::open(&restored_scene_path).is_ok());

    #[cfg(feature = "clip-decode")]
    {
        let original_project = Project::open(&scene).unwrap();
        let mut original_renderer = Renderer::new_with_inputs(
            &original_project.scene,
            original_project.render_inputs.clone(),
            Backend::Cpu,
        )
        .unwrap();
        let original = original_renderer
            .render(&original_project.scene, 5)
            .unwrap();
        let restored_project = Project::open(&restored_scene_path).unwrap();
        let mut restored_renderer = Renderer::new_with_inputs(
            &restored_project.scene,
            restored_project.render_inputs.clone(),
            Backend::Cpu,
        )
        .unwrap();
        let restored_frame = restored_renderer
            .render(&restored_project.scene, 5)
            .unwrap();
        assert_eq!(restored_frame.rgba, original.rgba);
    }
    fs::remove_dir_all(root).unwrap();
}
