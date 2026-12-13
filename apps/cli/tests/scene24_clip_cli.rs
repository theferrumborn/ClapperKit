//! Scene24 clip contracts are inspectable/validatable; preview fails closed.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap()
}

fn clip_scene() -> Value {
    json!({
        "schema_version": 24,
        "name": "clip-cli",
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

#[test]
fn clip_scene_validates_inspects_and_preview_fails_closed() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = base
        .join(".tmp")
        .join(format!("scene24-clip-cli-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("clips")).unwrap();
    fs::copy(
        base.join("fixtures/skill-audio-current-v1/project-sync/video.mp4"),
        root.join("clips/a.mp4"),
    )
    .unwrap();
    let scene = root.join("scene.json");
    fs::write(&scene, serde_json::to_vec(&clip_scene()).unwrap()).unwrap();

    let validate = run(&["validate", scene.to_str().unwrap()]);
    assert!(
        validate.status.success(),
        "{}",
        String::from_utf8_lossy(&validate.stderr)
    );
    let validated: Value = serde_json::from_slice(&validate.stdout).unwrap();
    assert_eq!(validated["valid"], true);
    assert_eq!(validated["schema_version"], 24);

    let inspect = run(&["inspect", scene.to_str().unwrap()]);
    assert!(
        inspect.status.success(),
        "{}",
        String::from_utf8_lossy(&inspect.stderr)
    );
    let inspected: Value = serde_json::from_slice(&inspect.stdout).unwrap();
    assert_eq!(inspected["schema_version"], 24);
    assert_eq!(inspected["asset_hashes"][0][0], "clip");

    let image = root.join("preview.png");
    let preview = run(&[
        "preview",
        scene.to_str().unwrap(),
        "--frame",
        "0",
        "--backend",
        "cpu",
        "--no-cache",
        "--output",
        image.to_str().unwrap(),
    ]);
    #[cfg(not(feature = "clip-decode"))]
    {
        assert!(!preview.status.success());
        let stderr = String::from_utf8_lossy(&preview.stderr);
        assert!(
            stderr.contains("video clip decoding is not enabled"),
            "{stderr}"
        );
        assert!(!image.exists());
    }
    #[cfg(feature = "clip-decode")]
    {
        assert!(
            preview.status.success(),
            "{}",
            String::from_utf8_lossy(&preview.stderr)
        );
        let png = fs::read(&image).unwrap();
        assert!(png.len() > 100);
    }
    fs::remove_dir_all(root).unwrap();
}
