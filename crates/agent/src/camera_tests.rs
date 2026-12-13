// Exercise camera authoring through admitted documents and the real CPU preview cache.
use super::*;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};

fn root() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "agent-camera-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
    fs::create_dir_all(&root).unwrap();
    root
}

fn value() -> Value {
    json!({"schema_version":6,"name":"Original admitted camera proof","width":48,"height":32,
        "fps":{"numerator":60,"denominator":1},"duration_frames":4,"background":[0,0,0,1],"fonts":[],
        "layers":[{"id":"view","color":[1,1,1,1],"content":{"type":"composition","composition":"view"}}],
        "compositions":[{"id":"view","width":48,"height":32,"duration_frames":4,"background":[0,0,0,0],
            "camera":{"position":[24,16,-1000],"projection":{"type":"perspective","focal_length_px":1000},
                "near":1,"far":3000,"animations":[{"property":"x","keyframes":[{"frame":0,"value":24},{"frame":3,"value":30}]}]},
            "layers":[{"id":"disc","depth":{"z":-500},"color":[1,0.2,0.1,1],
                "transform":{"x":24,"y":16},"content":{"type":"circle","radius":3}}]}]})
}

fn preview(engine: &Engine, output: &str) -> PreviewResult {
    engine
        .preview_frame(PreviewFrame {
            scene: "scene.json".into(),
            frame: 0,
            output: output.into(),
            backend: RenderBackend::Cpu,
            cache: true,
        })
        .unwrap()
}

#[test]
fn typed_update_camera_changes_current_pixels_but_future_key_edit_reuses_preview() {
    let root = root();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    let created = engine
        .add_scene(AddScene {
            scene: "scene.json".into(),
            document: serde_json::from_value(value()).unwrap(),
        })
        .unwrap();
    let first = preview(&engine, "first.png");
    assert!(!first.cache_hit);
    assert!(preview(&engine, "again.png").cache_hit);
    let mut future = value();
    future["compositions"][0]["camera"]["animations"][0]["keyframes"][1]["value"] = json!(36);
    let changed = engine
        .update_scene(UpdateScene {
            scene: "scene.json".into(),
            expected_hash: created.content_hash.clone(),
            document: serde_json::from_value(future.clone()).unwrap(),
        })
        .unwrap();
    assert_ne!(changed.content_hash, created.content_hash);
    let unaffected = preview(&engine, "future.png");
    assert!(
        unaffected.cache_hit,
        "a later key cannot change an exact frame-zero key"
    );
    assert_eq!(unaffected.frame_hash, first.frame_hash);
    future["compositions"][0]["camera"]["animations"][0]["keyframes"][0]["value"] = json!(27);
    engine
        .update_scene(UpdateScene {
            scene: "scene.json".into(),
            expected_hash: changed.content_hash,
            document: serde_json::from_value(future).unwrap(),
        })
        .unwrap();
    let moved = preview(&engine, "moved.png");
    assert!(!moved.cache_hit);
    assert_ne!(moved.frame_hash, first.frame_hash);
    assert_ne!(
        fs::read(root.join("moved.png")).unwrap(),
        fs::read(root.join("first.png")).unwrap()
    );
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn invalid_camera_and_legacy_nested_presence_are_rejected_without_persisting() {
    let root = root();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    let created = engine
        .add_scene(AddScene {
            scene: "scene.json".into(),
            document: serde_json::from_value(value()).unwrap(),
        })
        .unwrap();
    let before = fs::read(root.join("scene.json")).unwrap();
    let mut invalid = value();
    invalid["compositions"][0]["camera"]["near"] = json!(3000);
    let error = engine
        .update_scene(UpdateScene {
            scene: "scene.json".into(),
            expected_hash: created.content_hash.clone(),
            document: serde_json::from_value(invalid).unwrap(),
        })
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidScene);
    assert_eq!(fs::read(root.join("scene.json")).unwrap(), before);
    // Presence itself is forbidden in v5, including null camera and zero-valued nested depth.
    for field in ["camera", "depth"] {
        let mut legacy = value();
        legacy["schema_version"] = json!(5);
        legacy["compositions"][0]
            .as_object_mut()
            .unwrap()
            .remove("camera");
        legacy["compositions"][0]["layers"][0]
            .as_object_mut()
            .unwrap()
            .remove("depth");
        if field == "camera" {
            legacy["compositions"][0]["camera"] = Value::Null;
        } else {
            legacy["compositions"][0]["layers"][0]["depth"] = json!({"z":0});
        }
        let error = engine.dispatch("update_scene",json!({"scene":"scene.json","expected_hash":created.content_hash,"document":legacy})).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        assert_eq!(fs::read(root.join("scene.json")).unwrap(), before);
    }
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn admitted_camera_snapshot_survives_a_later_document_edit_during_async_av1_export() {
    let root = root();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    let created = engine
        .add_scene(AddScene {
            scene: "scene.json".into(),
            document: serde_json::from_value(value()).unwrap(),
        })
        .unwrap();
    // Holding the render lane makes admission and the subsequent edit deterministic.
    let lane = lock(&engine.render_lane).unwrap();
    let job = engine
        .render_video(
            serde_json::from_value(json!({
                "scene":"scene.json","output":"camera.mp4","backend":"cpu"
            }))
            .unwrap(),
        )
        .unwrap();
    let mut edited = value();
    edited["compositions"][0]["camera"]["animations"][0]["keyframes"][0]["value"] = json!(35);
    engine
        .update_scene(UpdateScene {
            scene: "scene.json".into(),
            expected_hash: created.content_hash.clone(),
            document: serde_json::from_value(edited).unwrap(),
        })
        .unwrap();
    drop(lane);
    let start = std::time::Instant::now();
    let done = loop {
        let status = engine
            .get_render_status(JobRequest {
                job_id: job.job_id.clone(),
            })
            .unwrap();
        if status.state.is_terminal() {
            break status;
        }
        assert!(
            start.elapsed() < std::time::Duration::from_secs(30),
            "{status:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    assert_eq!(done.state, JobState::Completed, "{:?}", done.error);
    assert_eq!(done.content_hash, created.content_hash);
    assert_eq!(done.stats.unwrap().frames_encoded, 4);
    assert!(
        fs::read(root.join("camera.mp4"))
            .unwrap()
            .windows(4)
            .any(|bytes| bytes == b"av01")
    );
    assert_eq!(engine.job_usage().unwrap().snapshot_bytes, 0);
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}
