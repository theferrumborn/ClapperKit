// Exercise scoped composition edits through the public dispatch boundary and real render jobs.
use super::*;
use serde_json::json;
use std::{
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

fn root() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "agent-composition-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
    fs::create_dir_all(&root).unwrap();
    root
}

fn document() -> Scene {
    serde_json::from_value(json!({"schema_version":5,"name":"Original scoped composition proof",
        "width":32,"height":32,"fps":{"numerator":30000,"denominator":1001},"duration_frames":3,
        "background":[0,0,0,0],"fonts":[],"layers":[
            {"id":"shared","color":[0,0,1,1],"content":{"type":"rect","width":4,"height":4}},
            {"id":"instance","color":[1,1,1,1],"content":{"type":"composition","composition":"card"}}],
        "compositions":[
            {"id":"card","width":24,"height":24,"duration_frames":3,"background":[0,0,0,0],"layers":[
                {"id":"shared","color":[1,0,0,1],"content":{"type":"rect","width":8,"height":8}}]},
            {"id":"other","width":8,"height":8,"duration_frames":3,"background":[0,0,0,0],"layers":[
                {"id":"shared","color":[0,1,0,1],"content":{"type":"rect","width":2,"height":2}}]}]})).unwrap()
}

fn info(engine: &Engine) -> ProjectInfo {
    engine
        .inspect_project(ProjectRequest {
            scene: "scene.json".into(),
        })
        .unwrap()
}

#[test]
fn scoped_dispatch_preserves_local_ids_legacy_root_and_optimistic_no_write_contract() {
    let root = root();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    let initial = engine
        .add_scene(AddScene {
            scene: "scene.json".into(),
            document: document(),
        })
        .unwrap();
    let animation =
        json!({"property":"x","keyframes":[{"frame":0,"value":1},{"frame":2,"value":10}]});
    let animated = engine
        .dispatch(
            "add_animation",
            json!({"scene":"scene.json","expected_hash":initial.content_hash,
        "composition":"card","layer_id":"shared","animation":animation}),
        )
        .unwrap();
    let changed = engine
        .dispatch(
            "apply_effect",
            json!({"scene":"scene.json","expected_hash":animated["content_hash"],
        "composition":"card","layer_id":"shared","effect":{"type":"blur","sigma":0.5}}),
        )
        .unwrap();
    // Omitted scope keeps older clients editing the root even when definitions reuse that layer ID.
    engine
        .dispatch(
            "add_animation",
            json!({"scene":"scene.json","expected_hash":changed["content_hash"],
        "layer_id":"shared","animation":animation}),
        )
        .unwrap();
    let current = info(&engine);
    let scene = Project::open(&root.join("scene.json")).unwrap().scene;
    assert_eq!(scene.layers[0].animations.len(), 1);
    assert!(scene.layers[0].effects.is_empty());
    assert_eq!(scene.compositions[0].layers[0].animations.len(), 1);
    assert_eq!(scene.compositions[0].layers[0].effects.len(), 1);
    assert!(scene.compositions[1].layers[0].animations.is_empty());
    assert!(scene.compositions[1].layers[0].effects.is_empty());
    assert_eq!(current.layers, 2);
    let before = fs::read(root.join("scene.json")).unwrap();
    for (operation, args, code) in [
        (
            "add_layer",
            json!({"scene":"scene.json","expected_hash":current.content_hash,"composition":"missing",
            "layer":{"id":"new","color":[1,1,1,1],"content":{"type":"circle","radius":2}}}),
            ErrorCode::NotFound,
        ),
        (
            "apply_effect",
            json!({"scene":"scene.json","expected_hash":current.content_hash,"composition":"card",
            "layer_id":"missing","effect":{"type":"blur","sigma":1}}),
            ErrorCode::NotFound,
        ),
        (
            "add_layer",
            json!({"scene":"scene.json","expected_hash":current.content_hash,"composition":"card",
            "layer":{"id":"shared","color":[1,1,1,1],"content":{"type":"circle","radius":2}}}),
            ErrorCode::InvalidScene,
        ),
        (
            "add_layer",
            json!({"scene":"scene.json","expected_hash":current.content_hash,"composition":"card",
            "layer":{"id":"cycle","color":[1,1,1,1],"content":{"type":"composition","composition":"card"}}}),
            ErrorCode::InvalidScene,
        ),
        (
            "apply_effect",
            json!({"scene":"scene.json","expected_hash":initial.content_hash,"composition":"card",
            "layer_id":"shared","effect":{"type":"blur","sigma":1}}),
            ErrorCode::Conflict,
        ),
    ] {
        assert_eq!(engine.dispatch(operation, args).unwrap_err().code, code);
        assert_eq!(fs::read(root.join("scene.json")).unwrap(), before);
    }
    // A library edit uses the whole document hash and leaves root-layer metadata backward compatible.
    let added = engine.dispatch("add_layer", json!({"scene":"scene.json","expected_hash":current.content_hash,
        "composition":"other","layer":{"id":"new","color":[1,1,1,1],"content":{"type":"circle","radius":2}}})).unwrap();
    assert_eq!(added["layers"], 2);
    assert_ne!(added["content_hash"], current.content_hash);
    assert_eq!(
        Project::open(&root.join("scene.json"))
            .unwrap()
            .scene
            .compositions[1]
            .layers
            .len(),
        2
    );
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn nested_cpu_preview_cache_and_async_av1_job_use_the_admitted_definition_snapshot() {
    let root = root();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    let created = engine
        .add_scene(AddScene {
            scene: "scene.json".into(),
            document: document(),
        })
        .unwrap();
    let preview = |output: &str| PreviewFrame {
        scene: "scene.json".into(),
        frame: 1,
        output: output.into(),
        backend: RenderBackend::Cpu,
        cache: true,
    };
    let first = engine.preview_frame(preview("first.png")).unwrap();
    let second = engine.preview_frame(preview("second.png")).unwrap();
    assert!(!first.cache_hit);
    assert!(second.cache_hit);
    assert_eq!(
        fs::read(root.join("first.png")).unwrap(),
        fs::read(root.join("second.png")).unwrap()
    );
    let lane = lock(&engine.render_lane).unwrap();
    let job = engine
        .render_video(RenderVideo {
            scene: "scene.json".into(),
            output: "nested.mp4".into(),
            audio_output: None,
            sync_manifest: None,
            resume_job_id: None,
            backend: RenderBackend::Cpu,
            options: RenderSettings::default(),
        })
        .unwrap();
    // Mutating the definition after admission must not change the content identity frozen into the job.
    let mut edited = document();
    edited.compositions[0].layers[0].color = [0., 1., 0., 1.];
    engine
        .update_scene(UpdateScene {
            scene: "scene.json".into(),
            expected_hash: created.content_hash.clone(),
            document: edited,
        })
        .unwrap();
    drop(lane);
    let start = Instant::now();
    let done = loop {
        let state = engine
            .get_render_status(JobRequest {
                job_id: job.job_id.clone(),
            })
            .unwrap();
        if state.state.is_terminal() {
            break state;
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "job did not finish: {state:?}"
        );
        thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(done.state, JobState::Completed, "{:?}", done.error);
    assert_eq!(done.content_hash, created.content_hash);
    assert_eq!(done.progress.frames_encoded, 3);
    assert_eq!(done.stats.unwrap().frames_encoded, 3);
    assert!(
        fs::read(root.join("nested.mp4"))
            .unwrap()
            .windows(4)
            .any(|bytes| bytes == b"av01")
    );
    let changed = engine.preview_frame(preview("changed.png")).unwrap();
    assert!(!changed.cache_hit);
    assert_ne!(changed.frame_hash, first.frame_hash);
    assert_eq!(engine.job_usage().unwrap().snapshot_bytes, 0);
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}
