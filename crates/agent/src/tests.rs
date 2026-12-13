// Exercise actual shared operations, encodes, queue ownership, process loss and bounded persistence.
use super::*;
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

#[test]
fn project_cancellation_is_preserved_as_typed_agent_error() {
    // Audio analysis cancellation must not be misreported as an invalid scene.
    let error = AgentError::from(rve_project::ProjectError::Cancelled);
    assert_eq!(error.code, ErrorCode::Cancelled);
}

fn sandbox() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "agent-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
    fs::create_dir(&root).unwrap();
    root
}

fn document(frames: u64) -> Scene {
    serde_json::from_value(json!({"schema_version":2,"name":"original agent test","width":64,"height":64,
        "fps":{"numerator":60000,"denominator":1001},"duration_frames":frames,"background":[0.03,0.05,0.08,1],"fonts":[],
        "layers":[{"id":"circle","content":{"type":"circle","radius":12},"color":[0.9,0.2,0.1,1],"transform":{"x":20,"y":20}}]})).unwrap()
}

fn add(engine: &Engine, frames: u64) -> ProjectInfo {
    engine
        .add_scene(AddScene {
            scene: "scene.json".into(),
            document: document(frames),
        })
        .unwrap()
}

#[cfg(unix)]
#[test]
fn overlapping_engine_roots_serialize_scene_mutations_and_reject_stale_edits() {
    use std::sync::{Arc, Barrier};

    let root = sandbox();
    fs::create_dir(root.join("nested")).unwrap();
    let outer = Engine::open(&root, AgentLimits::default()).unwrap();
    let initial = outer
        .add_scene(AddScene {
            scene: "nested/scene.json".into(),
            document: document(4),
        })
        .unwrap();
    // A stale edit preserves scene bytes even if it initializes the internal lease file.
    assert!(!root.join("nested/.rve").exists());
    let before_stale = fs::read(root.join("nested/scene.json")).unwrap();
    assert_eq!(
        outer
            .update_scene(UpdateScene {
                scene: "nested/scene.json".into(),
                expected_hash: "stale".into(),
                document: document(4),
            })
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    assert!(root.join("nested/.rve/.scene-write.lock").is_file());
    assert_eq!(
        fs::read(root.join("nested/scene.json")).unwrap(),
        before_stale
    );
    let inner = Engine::open(&root.join("nested"), AgentLimits::default()).unwrap();
    let barrier = Arc::new(Barrier::new(2));
    let (left, right) = thread::scope(|scope| {
        let first = barrier.clone();
        let hash = initial.content_hash.clone();
        let outer = &outer;
        let left = scope.spawn(move || {
            let mut scene = document(4);
            scene.name = "outer winner".into();
            first.wait();
            outer.update_scene(UpdateScene {
                scene: "nested/scene.json".into(),
                expected_hash: hash,
                document: scene,
            })
        });
        let second = barrier.clone();
        let hash = initial.content_hash.clone();
        let inner = &inner;
        let right = scope.spawn(move || {
            let mut scene = document(4);
            scene.name = "inner winner".into();
            second.wait();
            inner.update_scene(UpdateScene {
                scene: "scene.json".into(),
                expected_hash: hash,
                document: scene,
            })
        });
        (left.join().unwrap(), right.join().unwrap())
    });
    // One request wins; its competitor sees either the held lease or the updated hash.
    assert_eq!(usize::from(left.is_ok()) + usize::from(right.is_ok()), 1);
    let rejected = if let Err(error) = left {
        error
    } else {
        right.unwrap_err()
    };
    assert!(matches!(
        rejected.code,
        ErrorCode::Busy | ErrorCode::Conflict
    ));
    let final_bytes = fs::read(root.join("nested/scene.json")).unwrap();
    let final_scene: Scene = serde_json::from_slice(&final_bytes).unwrap();
    assert!(matches!(
        final_scene.name.as_str(),
        "outer winner" | "inner winner"
    ));
    assert_eq!(
        inner
            .update_scene(UpdateScene {
                scene: "scene.json".into(),
                expected_hash: initial.content_hash,
                document: document(4),
            })
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    assert_eq!(
        fs::read(root.join("nested/scene.json")).unwrap(),
        final_bytes
    );
    assert!(!fs::read_dir(root.join("nested")).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".partial")
    }));
    drop(inner);
    drop(outer);
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
#[ignore = "helper subprocess invoked by scene writer contention test"]
fn scene_writer_lock_child() {
    let root = PathBuf::from(std::env::var_os("RVE_AGENT_SCENE_LOCK_ROOT").unwrap());
    let _lease = rve_project::scene_writer::SceneWriterLease::try_acquire(&root)
        .unwrap()
        .unwrap();
    fs::write(root.join("scene-writer-ready"), b"ready").unwrap();
    loop {
        thread::sleep(Duration::from_secs(1));
    }
}

#[cfg(unix)]
#[test]
fn scene_mutations_report_busy_while_another_process_holds_lease() {
    use std::process::{Child, Command, Stdio};

    struct ChildGuard(Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let root = sandbox();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    let initial = add(&engine, 4);
    let original = fs::read(root.join("scene.json")).unwrap();
    let mut child = ChildGuard(
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::scene_writer_lock_child", "--ignored"])
            .env("RVE_AGENT_SCENE_LOCK_ROOT", &root)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while !root.join("scene-writer-ready").exists() {
        assert!(Instant::now() < deadline, "lock holder did not start");
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "lock holder exited prematurely"
        );
        thread::sleep(Duration::from_millis(10));
    }
    let error = engine
        .update_scene(UpdateScene {
            scene: "scene.json".into(),
            expected_hash: initial.content_hash.clone(),
            document: document(4),
        })
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Busy);
    // Every existing edit wrapper delegates to the same leased mutation path.
    let layer = serde_json::from_value(json!({"id":"square","content":{"type":"rect","width":8,"height":8},"color":[0.1,0.7,0.9,1]})).unwrap();
    assert_eq!(
        engine
            .add_layer(AddLayer {
                scene: "scene.json".into(),
                expected_hash: initial.content_hash.clone(),
                composition: None,
                layer,
            })
            .unwrap_err()
            .code,
        ErrorCode::Busy
    );
    let animation = serde_json::from_value(
        json!({"property":"x","keyframes":[{"frame":0,"value":10},{"frame":3,"value":30}]}),
    )
    .unwrap();
    assert_eq!(
        engine
            .add_animation(AddAnimation {
                scene: "scene.json".into(),
                expected_hash: initial.content_hash.clone(),
                composition: None,
                layer_id: "circle".into(),
                animation,
            })
            .unwrap_err()
            .code,
        ErrorCode::Busy
    );
    assert_eq!(
        engine
            .apply_effect(ApplyEffect {
                scene: "scene.json".into(),
                expected_hash: initial.content_hash.clone(),
                composition: None,
                layer_id: "circle".into(),
                effect: rve_scene::Effect::Blur { sigma: 0.5 },
            })
            .unwrap_err()
            .code,
        ErrorCode::Busy
    );
    assert_eq!(
        engine
            .apply_style(ApplyStyle {
                scene: "scene.json".into(),
                expected_hash: initial.content_hash.clone(),
                style: "bauhaus".into(),
            })
            .unwrap_err()
            .code,
        ErrorCode::Busy
    );
    assert_eq!(fs::read(root.join("scene.json")).unwrap(), original);
    // Process loss drops the OS lock without deleting the shared lock filename.
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    let mut edited = document(4);
    edited.name = "after lock release".into();
    let changed = engine
        .update_scene(UpdateScene {
            scene: "scene.json".into(),
            expected_hash: initial.content_hash,
            document: edited,
        })
        .unwrap();
    assert_eq!(changed.name, "after lock release");
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn reserved_engine_namespace_case_alias_regression() {
    let root = sandbox();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    fs::create_dir(root.join("normal")).unwrap();
    let case_insensitive = root.join(".RVE").try_exists().unwrap();
    let coordination = root.join(".rve-staging.lock");
    let sentinel = serde_json::to_vec(&document(2)).unwrap();
    fs::write(&coordination, &sentinel).unwrap();
    let held = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&coordination)
        .unwrap();
    held.lock().unwrap();
    let aliases = [
        ".RVE/jobs/denied.json",
        ".rVe/jobs/denied.json",
        ".RVE-STAGING.lock",
        ".rve-staging.lock",
        ".rve-bundle-123-0.partial",
        ".RvE-audio-123-0.partial/payload.wav",
        "normal/.RVE/jobs/denied.json",
        "normal/.RVE-STAGING.lock",
    ];
    for path in aliases {
        assert_eq!(
            engine
                .add_scene(AddScene {
                    scene: path.into(),
                    document: document(2)
                })
                .unwrap_err()
                .code,
            ErrorCode::UnsafePath
        );
        assert_eq!(
            engine
                .inspect_project(ProjectRequest { scene: path.into() })
                .unwrap_err()
                .code,
            ErrorCode::UnsafePath
        );
        assert_eq!(
            engine
                .preview_frame(PreviewFrame {
                    scene: path.into(),
                    frame: 0,
                    output: "never.png".into(),
                    backend: RenderBackend::Cpu,
                    cache: false
                })
                .unwrap_err()
                .code,
            ErrorCode::UnsafePath
        );
        // A missing source would fail lookup if output validation happened after source admission.
        assert_eq!(
            engine
                .preview_frame(PreviewFrame {
                    scene: "missing.json".into(),
                    frame: 0,
                    output: path.into(),
                    backend: RenderBackend::Cpu,
                    cache: false
                })
                .unwrap_err()
                .code,
            ErrorCode::UnsafePath
        );
        let mut source = request("never.mp4");
        source.scene = path.into();
        assert_eq!(
            engine.render_video(source).unwrap_err().code,
            ErrorCode::UnsafePath
        );
        assert_eq!(
            engine.render_video(request(path)).unwrap_err().code,
            ErrorCode::UnsafePath
        );
        let mut audio = request("never.mp4");
        audio.audio_output = Some(path.into());
        audio.sync_manifest = Some("never-sync.json".into());
        assert_eq!(
            engine.render_video(audio).unwrap_err().code,
            ErrorCode::UnsafePath
        );
        let mut manifest = request("never.mp4");
        manifest.audio_output = Some("never.wav".into());
        manifest.sync_manifest = Some(path.into());
        assert_eq!(
            engine.render_video(manifest).unwrap_err().code,
            ErrorCode::UnsafePath
        );
    }
    assert_eq!(
        engine
            .update_scene(UpdateScene {
                scene: ".RVE-STAGING.lock".into(),
                expected_hash: "irrelevant".into(),
                document: document(2)
            })
            .unwrap_err()
            .code,
        ErrorCode::UnsafePath
    );
    assert_eq!(
        engine
            .create_project(CreateProject {
                directory: ".RvE-new".into(),
                style: "flat-vector".into()
            })
            .unwrap_err()
            .code,
        ErrorCode::UnsafePath
    );
    assert_eq!(fs::read(&coordination).unwrap(), sentinel);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(
            held.metadata().unwrap().ino(),
            coordination.metadata().unwrap().ino(),
            "reserved coordination inode must stay unchanged"
        );
    }
    assert_eq!(fs::read_dir(root.join(".rve/jobs")).unwrap().count(), 0);
    assert_eq!(engine.job_usage().unwrap().snapshot_bytes, 0);
    assert_eq!(engine.job_usage().unwrap().retained_records, 0);
    assert!(!root.join(".rve/audio-inputs").exists());
    for path in [
        "ordinary.json",
        ".rve_notes.json",
        ".rvex.json",
        "normal/scene.json",
    ] {
        engine
            .add_scene(AddScene {
                scene: path.into(),
                document: document(2),
            })
            .unwrap();
    }
    eprintln!(
        "fixed reserved-path proof: {}",
        json!({"case_insensitive_alias_exists":case_insensitive,
        "rejected_alias_variants":aliases.len(),"internal_job_records":0,"coordination_inode_preserved":true,
        "snapshot_bytes":engine.job_usage().unwrap().snapshot_bytes,"ordinary_documents_created":4})
    );
    drop(held);
    drop(engine);
    let reopened = Engine::open(&root, AgentLimits::default()).unwrap();
    drop(reopened);
    fs::remove_dir_all(root).unwrap();
}

fn request(output: &str) -> RenderVideo {
    RenderVideo {
        scene: "scene.json".into(),
        output: output.into(),
        audio_output: None,
        sync_manifest: None,
        resume_job_id: None,
        backend: RenderBackend::Cpu,
        options: RenderSettings::default(),
    }
}

fn status(engine: &Engine, job: &JobStatus) -> JobStatus {
    engine
        .get_render_status(JobRequest {
            job_id: job.job_id.clone(),
        })
        .unwrap()
}

fn wait(engine: &Engine, job: &JobStatus, terminal: bool) -> JobStatus {
    let started = Instant::now();
    loop {
        let value = status(engine, job);
        if if terminal {
            value.state.is_terminal()
        } else {
            value.state == JobState::Running
        } {
            return value;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "job did not reach expected state: {:?}",
            value
        );
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn shared_mutations_are_typed_optimistic_and_validate_before_writing() {
    let root = sandbox();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    assert_eq!(engine.list_styles().unwrap().len(), 3);
    let created = engine
        .create_project(CreateProject {
            directory: "original".into(),
            style: "flat-vector".into(),
        })
        .unwrap();
    assert_eq!(created.scene, Path::new("original/scene.json"));
    let original = add(&engine, 4);
    let layer = serde_json::from_value(json!({"id":"square","content":{"type":"rect","width":8,"height":8},"color":[0.1,0.7,0.9,1]})).unwrap();
    let changed = engine
        .add_layer(AddLayer {
            scene: "scene.json".into(),
            expected_hash: original.content_hash.clone(),
            composition: None,
            layer,
        })
        .unwrap();
    assert_eq!(changed.layers, 2);
    let before = fs::read(root.join("scene.json")).unwrap();
    let failure = engine
        .apply_style(ApplyStyle {
            scene: "scene.json".into(),
            expected_hash: original.content_hash,
            style: "bauhaus".into(),
        })
        .unwrap_err();
    assert_eq!(failure.code, ErrorCode::Conflict);
    assert_eq!(fs::read(root.join("scene.json")).unwrap(), before);
    let animation = serde_json::from_value(
        json!({"property":"x","keyframes":[{"frame":0,"value":10},{"frame":3,"value":30}]}),
    )
    .unwrap();
    let animated = engine
        .add_animation(AddAnimation {
            scene: "scene.json".into(),
            expected_hash: changed.content_hash,
            composition: None,
            layer_id: "circle".into(),
            animation,
        })
        .unwrap();
    let effected = engine
        .apply_effect(ApplyEffect {
            scene: "scene.json".into(),
            expected_hash: animated.content_hash,
            composition: None,
            layer_id: "circle".into(),
            effect: rve_scene::Effect::Blur { sigma: 0.5 },
        })
        .unwrap();
    let styled = engine
        .apply_style(ApplyStyle {
            scene: "scene.json".into(),
            expected_hash: effected.content_hash,
            style: "bauhaus".into(),
        })
        .unwrap();
    let mut next = Project::open(&root.join("scene.json")).unwrap().scene;
    next.name = "edited through shared API".into();
    let updated = engine
        .update_scene(UpdateScene {
            scene: "scene.json".into(),
            expected_hash: styled.content_hash,
            document: next,
        })
        .unwrap();
    assert_eq!(updated.name, "edited through shared API");
    assert!(
        engine
            .validate_project(ProjectRequest {
                scene: "scene.json".into()
            })
            .unwrap()
            .valid
    );
    let source = fs::read(root.join("scene.json")).unwrap();
    let failure = engine
        .apply_effect(ApplyEffect {
            scene: "scene.json".into(),
            expected_hash: updated.content_hash,
            composition: None,
            layer_id: "circle".into(),
            effect: rve_scene::Effect::Blur { sigma: f64::NAN },
        })
        .unwrap_err();
    assert_eq!(failure.code, ErrorCode::InvalidScene);
    assert_eq!(fs::read(root.join("scene.json")).unwrap(), source);
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn capability_paths_schema_errors_and_exclusive_previews_are_enforced() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Engine>();
    let root = sandbox();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    add(&engine, 2);
    for path in [
        "../escape.json",
        "/tmp/out.json",
        ".rve/jobs/hidden.json",
        "a\\b",
        "a:b",
        "./scene.json",
    ] {
        assert_eq!(
            engine
                .inspect_project(ProjectRequest { scene: path.into() })
                .unwrap_err()
                .code,
            ErrorCode::UnsafePath
        );
    }
    assert!(
        serde_json::from_value::<RenderVideo>(
            json!({"scene":"scene.json","output":"x.mp4","shell":"echo unsafe"})
        )
        .is_err()
    );
    assert!(
        schemars::schema_for!(ApplyEffect)
            .as_value()
            .to_string()
            .contains("expected_hash")
    );
    assert_eq!(
        engine
            .dispatch("list_styles", json!({}))
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        engine
            .dispatch("list_styles", json!({"command":"unsafe"}))
            .unwrap_err()
            .code,
        ErrorCode::InvalidRequest
    );
    assert_eq!(
        engine.dispatch("shell", json!({})).unwrap_err().code,
        ErrorCode::InvalidRequest
    );
    assert_eq!(
        engine
            .dispatch("inspect_project", json!({"scene":"scene.json"}))
            .unwrap()["total_frames"],
        2
    );
    assert_eq!(
        Engine::open(&root, AgentLimits::default())
            .err()
            .unwrap()
            .code,
        ErrorCode::Busy
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("scene.json"), root.join("alias.json")).unwrap();
        assert_eq!(
            engine
                .inspect_project(ProjectRequest {
                    scene: "alias.json".into()
                })
                .unwrap_err()
                .code,
            ErrorCode::UnsafePath
        );
    }
    let preview = || PreviewFrame {
        scene: "scene.json".into(),
        frame: 0,
        output: "preview.png".into(),
        backend: RenderBackend::Cpu,
        cache: true,
    };
    let first = engine.preview_frame(preview()).unwrap();
    assert!(!first.cache_hit);
    assert_eq!(
        engine.preview_frame(preview()).unwrap_err().code,
        ErrorCode::Conflict
    );
    let mut second = preview();
    second.output = "preview-again.png".into();
    let second = engine.preview_frame(second).unwrap();
    assert!(second.cache_hit);
    assert_eq!(first.frame_hash, second.frame_hash);
    assert_eq!(
        fs::read(root.join("preview.png")).unwrap(),
        fs::read(root.join("preview-again.png")).unwrap()
    );
    assert_eq!(engine.job_usage().unwrap().snapshot_bytes, 0);
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}

// This parser inspects actual independent MP4 box framing, not exporter counters alone.
fn sample_count(bytes: &[u8]) -> u32 {
    let mut count = 0;
    let mut remaining = bytes;
    while !remaining.is_empty() {
        assert!(remaining.len() >= 8);
        let size = u32::from_be_bytes(remaining[..4].try_into().unwrap()) as usize;
        assert!((8..=remaining.len()).contains(&size));
        let kind = &remaining[4..8];
        let payload = &remaining[8..size];
        if kind == b"moof" || kind == b"traf" {
            count += sample_count(payload);
        }
        if kind == b"trun" {
            count += u32::from_be_bytes(payload[4..8].try_into().unwrap());
        }
        remaining = &remaining[size..];
    }
    count
}

#[test]
fn audio_snapshot_metadata_is_charged_and_audio_jobs_fail_explicitly() {
    let root = sandbox();
    // Independently write an original mono PCM16 RIFF fixture without another codec dependency.
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36u32 + 2048).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&48000u32.to_le_bytes());
    wav.extend_from_slice(&96000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&2048u32.to_le_bytes());
    wav.resize(44 + 2048, 0);
    fs::write(root.join("original.wav"), &wav).unwrap();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    let mut value = serde_json::to_value(document(2)).unwrap();
    value["schema_version"] = json!(3);
    value["audio"] = json!({"sample_rate":48000,"channels":1,"assets":[{"id":"sound","path":"original.wav"}],
        "tracks":[{"id":"track","asset":"sound","start_frame":0,"end_frame":1,"source_end_sample":512,"channel_map":[[1]]}]});
    let info = engine
        .add_scene(AddScene {
            scene: "scene.json".into(),
            document: serde_json::from_value(value.clone()).unwrap(),
        })
        .unwrap();
    let snapshot = engine.capture(Path::new("scene.json")).unwrap();
    assert!(snapshot.project.audio_inputs.resident_bytes() > 0);
    assert_eq!(snapshot.project.audio_inputs.disk_bytes(), wav.len() as u64);
    assert_eq!(
        engine.job_usage().unwrap().snapshot_bytes,
        snapshot_bytes(&snapshot.project).unwrap()
    );
    drop(snapshot);
    assert_eq!(engine.job_usage().unwrap().snapshot_bytes, 0);
    assert_eq!(
        engine
            .render_video(request("silent-omission.mp4"))
            .unwrap_err()
            .code,
        ErrorCode::InvalidRequest
    );
    assert_eq!(engine.job_usage().unwrap().retained_records, 0);
    let before = fs::read(root.join("scene.json")).unwrap();
    value["audio"]["tracks"][0]["source_end_sample"] = json!(99999);
    let error = engine
        .update_scene(UpdateScene {
            scene: "scene.json".into(),
            expected_hash: info.content_hash,
            document: serde_json::from_value(value).unwrap(),
        })
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidScene);
    assert_eq!(fs::read(root.join("scene.json")).unwrap(), before);
    assert!(!root.join("silent-omission.mp4").exists());
    let mut requested = request("audio-video.mp4");
    requested.audio_output = Some("audio.wav".into());
    requested.sync_manifest = Some("sync.json".into());
    let lane = lock(&engine.render_lane).unwrap();
    let job = engine.render_video(requested.clone()).unwrap();
    wait(&engine, &job, false);
    let mut conflict = requested;
    conflict.output = "different.mp4".into();
    assert_eq!(
        engine.render_video(conflict).unwrap_err().code,
        ErrorCode::Conflict
    );
    assert_eq!(
        engine
            .preview_frame(PreviewFrame {
                scene: "scene.json".into(),
                frame: 0,
                output: "audio.wav".into(),
                backend: RenderBackend::Cpu,
                cache: false
            })
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    drop(lane);
    let done = wait(&engine, &job, true);
    assert_eq!(done.state, JobState::Completed, "{:?}", done.error);
    assert_eq!(done.audio_stats.unwrap().sample_frames, 1601); // floor(2 * 1001 * 48000 / 60000).
    assert_eq!(
        sample_count(&fs::read(root.join("audio-video.mp4")).unwrap()),
        2
    );
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("sync.json")).unwrap()).unwrap();
    assert_eq!(manifest["audio"]["sample_frames"], 1601);
    assert_eq!(manifest["video"]["frames"], 2);
    assert_eq!(
        manifest["audio"]["blake3"],
        blake3::hash(&fs::read(root.join("audio.wav")).unwrap())
            .to_hex()
            .to_string()
    );
    assert_eq!(
        manifest["video"]["blake3"],
        blake3::hash(&fs::read(root.join("audio-video.mp4")).unwrap())
            .to_hex()
            .to_string()
    );
    let limits = rve_audio::AudioLimits::default();
    let mut decoded =
        rve_audio::WavSource::new(fs::File::open(root.join("audio.wav")).unwrap(), &limits)
            .unwrap();
    let mut frames = 0;
    while let Some(block) = rve_audio::AudioSource::read_block(&mut decoded, 137).unwrap() {
        frames += block.frames() as u64;
    }
    assert_eq!(frames, 1601);
    assert_eq!(engine.job_usage().unwrap().snapshot_bytes, 0);
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn audio_driver_job_is_cancellable_while_envelope_store_is_busy() {
    let root = sandbox();
    // A small original PCM file keeps admission quick while the store lock holds analysis.
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36u32 + 2048).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&48000u32.to_le_bytes());
    wav.extend_from_slice(&96000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&2048u32.to_le_bytes());
    wav.resize(44 + 2048, 0);
    fs::write(root.join("original.wav"), wav).unwrap();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    let mut value = serde_json::to_value(document(2)).unwrap();
    value["schema_version"] = json!(16);
    value["audio"] = json!({"sample_rate":48000,"channels":1,"assets":[{"id":"sound","path":"original.wav"}],
        "tracks":[{"id":"track","asset":"sound","start_frame":0,"end_frame":2,"channel_map":[[1]]}]});
    value["layers"][0]["audio_driver"] = json!({"property":"x","measure":"peak","window_samples":128,
        "gain":1.0,"bias":0.0,"min":0.0,"max":2.0});
    engine
        .add_scene(AddScene {
            scene: "scene.json".into(),
            document: serde_json::from_value(value).unwrap(),
        })
        .unwrap();
    let store = root.join(".rve/audio-envelopes");
    // Add/inspect capture metadata and WAV bytes without starting envelope analysis.
    assert!(!store.exists());
    fs::create_dir_all(&store).unwrap();
    let owner = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(store.join("owner.lock"))
        .unwrap();
    owner.lock().unwrap();
    // An invalid frame rejects before waiting for expensive envelope preparation.
    let started = Instant::now();
    let invalid = engine
        .preview_frame_cancellable(
            PreviewFrame {
                scene: "scene.json".into(),
                output: "invalid-preview.png".into(),
                frame: 2,
                backend: RenderBackend::Cpu,
                cache: false,
            },
            || started.elapsed() >= Duration::from_secs(2),
        )
        .unwrap_err();
    assert_eq!(invalid.code, ErrorCode::Render);
    assert!(!root.join("invalid-preview.png").exists());
    // The preview must abandon a live envelope-store wait without publishing a PNG.
    let started = Instant::now();
    let error = engine
        .preview_frame_cancellable(
            PreviewFrame {
                scene: "scene.json".into(),
                output: "cancelled-preview.png".into(),
                frame: 0,
                backend: RenderBackend::Cpu,
                cache: false,
            },
            || started.elapsed() >= Duration::from_millis(100),
        )
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(!root.join("cancelled-preview.png").exists());
    assert_eq!(engine.job_usage().unwrap().snapshot_bytes, 0);
    let mut requested = request("cancelled.mp4");
    requested.audio_output = Some("cancelled.wav".into());
    requested.sync_manifest = Some("cancelled-sync.json".into());
    let start = Instant::now();
    let job = engine.render_video(requested).unwrap();
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "analysis must not block job admission"
    );
    wait(&engine, &job, false);
    engine
        .cancel_render(JobRequest {
            job_id: job.job_id.clone(),
        })
        .unwrap();
    let done = wait(&engine, &job, true);
    assert_eq!(done.state, JobState::Cancelled, "{:?}", done.error);
    assert!(!root.join("cancelled.mp4").exists());
    assert!(!root.join("cancelled.wav").exists());
    assert!(!root.join("cancelled-sync.json").exists());
    drop(owner);
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn render_admission_cancels_during_wav_snapshot_without_creating_a_job() {
    let root = sandbox();
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36u32 + 2048).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&48000u32.to_le_bytes());
    wav.extend_from_slice(&96000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&2048u32.to_le_bytes());
    wav.resize(44 + 2048, 0);
    fs::write(root.join("original.wav"), wav).unwrap();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    let mut value = serde_json::to_value(document(2)).unwrap();
    value["schema_version"] = json!(3);
    value["audio"] = json!({"sample_rate":48000,"channels":1,"assets":[{"id":"sound","path":"original.wav"}],
        "tracks":[{"id":"track","asset":"sound","start_frame":0,"end_frame":2,"channel_map":[[1]]}]});
    engine
        .add_scene(AddScene {
            scene: "scene.json".into(),
            document: serde_json::from_value(value).unwrap(),
        })
        .unwrap();
    let mut requested = request("never.mp4");
    requested.audio_output = Some("never.wav".into());
    requested.sync_manifest = Some("never-sync.json".into());
    let observed = std::cell::Cell::new(false);
    let error = engine
        .render_video_cancellable(requested, || {
            let found = fs::read_dir(root.join(".rve/audio-inputs"))
                .ok()
                .into_iter()
                .flatten()
                .filter_map(Result::ok)
                .any(|entry| {
                    entry
                        .path()
                        .join("payload.wav")
                        .metadata()
                        .is_ok_and(|metadata| metadata.len() > 0)
                });
            observed.set(observed.get() || found);
            found
        })
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Cancelled);
    assert!(observed.get());
    assert_eq!(engine.job_usage().unwrap().retained_records, 0);
    assert_eq!(engine.job_usage().unwrap().snapshot_bytes, 0);
    assert!(!root.join("never.mp4").exists());
    // Inspection uses the same cancellable bounded WAV admission and releases its lease.
    let inspection = engine
        .inspect_project_view_cancellable(
            InspectProject {
                scene: "scene.json".into(),
                include_document: true,
                audio_analysis: None,
                recipe_storage_hash: None,
            },
            || {
                fs::read_dir(root.join(".rve/audio-inputs"))
                    .ok()
                    .into_iter()
                    .flatten()
                    .filter_map(Result::ok)
                    .any(|entry| {
                        entry
                            .path()
                            .join("payload.wav")
                            .metadata()
                            .is_ok_and(|metadata| metadata.len() > 0)
                    })
            },
        )
        .unwrap_err();
    assert_eq!(inspection.code, ErrorCode::Cancelled);
    assert_eq!(engine.job_usage().unwrap().snapshot_bytes, 0);
    assert!(root.join("original.wav").exists());
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn occupied_preview_lane_rejects_before_audio_admission_and_releases_on_error() {
    let root = sandbox();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    fs::write(root.join("invalid.wav"), b"not a PCM WAV header").unwrap();
    let mut value = serde_json::to_value(document(2)).unwrap();
    value["schema_version"] = json!(3);
    value["audio"] = json!({"sample_rate":48000,"channels":1,
        "assets":(0..32).map(|index|json!({"id":format!("input{index}"),"path":"invalid.wav"})).collect::<Vec<_>>(),"tracks":[]});
    let invalid: Scene = serde_json::from_value(value).unwrap();
    invalid.validate().unwrap();
    fs::write(
        root.join("scene.json"),
        serde_json::to_vec(&invalid).unwrap(),
    )
    .unwrap();
    let preview = || PreviewFrame {
        scene: "scene.json".into(),
        frame: 0,
        output: "preview.png".into(),
        backend: RenderBackend::Cpu,
        cache: false,
    };
    let before = engine.job_usage().unwrap();
    let lane = lock(&engine.render_lane).unwrap();
    assert_eq!(
        engine.preview_frame(preview()).unwrap_err().code,
        ErrorCode::Busy
    );
    assert_eq!(
        engine.job_usage().unwrap().snapshot_bytes,
        before.snapshot_bytes
    );
    // Attempted audio admission creates this namespace even when the bad header then fails.
    assert!(
        !root.join(".rve/audio-inputs").exists(),
        "busy preview must not create even an audio staging namespace"
    );
    assert!(!root.join("preview.png").exists());
    drop(lane);
    assert_eq!(
        engine.preview_frame(preview()).unwrap_err().code,
        ErrorCode::InvalidScene
    );
    assert!(
        root.join(".rve/audio-inputs").exists(),
        "fixture must actually reach audio admission when the lane is free"
    );
    assert!(
        engine.render_lane.try_lock().is_ok(),
        "capture failure must release the preview lane"
    );
    assert_eq!(engine.job_usage().unwrap().snapshot_bytes, 0);
    fs::write(
        root.join("scene.json"),
        serde_json::to_vec(&document(2)).unwrap(),
    )
    .unwrap();
    assert_eq!(engine.preview_frame(preview()).unwrap().width, 64);
    assert!(engine.render_lane.try_lock().is_ok());
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn uncached_job_renders_and_reopens_its_checkpoint_without_cache_files() {
    // Default-on is published as an optional schema field, matching actual decoding.
    let schema = serde_json::to_value(schemars::schema_for!(RenderSettings)).unwrap();
    assert_eq!(
        schema["properties"]["frame_cache"]["default"], true,
        "{schema}"
    );
    assert!(serde_json::from_value::<RenderSettings>(json!({"frame_cache": null})).is_err());
    assert_eq!(schema["properties"]["pipeline"]["default"], false);
    assert!(serde_json::from_value::<RenderSettings>(json!({"pipeline": null})).is_err());
    let root = sandbox();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    add(&engine, 3);
    // The default serialized settings remain unchanged for old durable job checksums.
    assert_eq!(
        serde_json::to_value(RenderSettings::default()).unwrap(),
        json!({"speed":10,"quantizer":100,"threads":2,"fragment_frames":30})
    );
    let mut request = request("uncached.mp4");
    request.options.frame_cache = false;
    request.options.pipeline = true;
    let job = engine.render_video(request).unwrap();
    let done = wait(&engine, &job, true);
    assert_eq!(done.state, JobState::Completed, "{:?}", done.error);
    assert_eq!(done.progress.frames_encoded, 3);
    assert_eq!(done.progress.frames_requested, 3);
    assert_eq!(
        (done.progress.cache_hits, done.progress.cache_misses),
        (0, 0)
    );
    assert_eq!(done.progress.rendered_output_frames, 3);
    assert!(!root.join(".rve/cache").exists());
    assert_eq!(
        sample_count(&fs::read(root.join("uncached.mp4")).unwrap()),
        3
    );
    let id = job.job_id;
    drop(engine);
    let reopened = Engine::open(&root, AgentLimits::default()).unwrap();
    let recovered = reopened
        .get_render_status(JobRequest { job_id: id })
        .unwrap();
    assert_eq!(recovered.state, JobState::Completed);
    assert!(!recovered.options.frame_cache);
    assert!(recovered.options.pipeline);
    assert_eq!(recovered.checkpoint.unwrap().frames_requested, 3);
    drop(reopened);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn pipelined_job_preserves_cached_frame_and_movie_results() {
    let root = sandbox();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    add(&engine, 3);
    let mut pipelined = request("pipeline.mp4");
    pipelined.options.pipeline = true;
    let job = engine.render_video(pipelined).unwrap();
    let done = wait(&engine, &job, true);
    assert_eq!(done.state, JobState::Completed, "{:?}", done.error);
    assert_eq!(done.progress.cache_hits + done.progress.cache_misses, 3);
    assert!(root.join(".rve/cache").is_dir());
    // Identical settings and lossless cached frames yield the same AV1 movie.
    let serial = engine.render_video(request("serial.mp4")).unwrap();
    let done = wait(&engine, &serial, true);
    assert_eq!(done.state, JobState::Completed, "{:?}", done.error);
    assert_eq!(
        fs::read(root.join("pipeline.mp4")).unwrap(),
        fs::read(root.join("serial.mp4")).unwrap()
    );
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn admitted_export_uses_snapshot_and_releases_inputs_after_real_encode() {
    let root = sandbox();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    let info = add(&engine, 3);
    let lane = lock(&engine.render_lane).unwrap();
    let job = engine.render_video(request("movie.mp4")).unwrap();
    wait(&engine, &job, false);
    // An admitted project is immutable even if the source is edited before its first frame.
    fs::write(
        root.join("scene.json"),
        serde_json::to_vec(&document(9)).unwrap(),
    )
    .unwrap();
    assert_eq!(status(&engine, &job).content_hash, info.content_hash);
    drop(lane);
    let done = wait(&engine, &job, true);
    assert_eq!(done.state, JobState::Completed, "{:?}", done.error);
    assert_eq!(done.progress.frames_encoded, 3);
    assert_eq!(done.stats.unwrap().frames_encoded, 3);
    assert_eq!(sample_count(&fs::read(root.join("movie.mp4")).unwrap()), 3);
    assert_eq!(engine.job_usage().unwrap().snapshot_bytes, 0);
    let id = job.job_id;
    drop(engine);
    let reopened = Engine::open(&root, AgentLimits::default()).unwrap();
    assert_eq!(
        reopened
            .get_render_status(JobRequest { job_id: id })
            .unwrap()
            .state,
        JobState::Completed
    );
    drop(reopened);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn queue_cancel_drops_snapshot_and_running_cancel_never_publishes() {
    let root = sandbox();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    add(&engine, 3);
    let lane = lock(&engine.render_lane).unwrap();
    let first = engine.render_video(request("first.mp4")).unwrap();
    wait(&engine, &first, false);
    assert_eq!(
        engine
            .preview_frame(PreviewFrame {
                scene: "scene.json".into(),
                frame: 0,
                output: "busy.png".into(),
                backend: RenderBackend::Cpu,
                cache: false
            })
            .unwrap_err()
            .code,
        ErrorCode::Busy
    );
    let second = engine.render_video(request("queued.mp4")).unwrap();
    let before = engine.job_usage().unwrap();
    assert_eq!(before.active_jobs, 2);
    assert_eq!(before.queued_jobs, 1);
    assert_eq!(
        engine
            .render_video(request("rejected.mp4"))
            .unwrap_err()
            .code,
        ErrorCode::Capacity
    );
    let cancelled = engine
        .cancel_render(JobRequest {
            job_id: second.job_id.clone(),
        })
        .unwrap();
    assert_eq!(cancelled.state, JobState::Cancelled);
    let after = engine.job_usage().unwrap();
    assert_eq!(after.queued_jobs, 0);
    assert!(after.snapshot_bytes < before.snapshot_bytes);
    assert_eq!(before.snapshot_bytes, after.snapshot_bytes * 2);
    let stopping = engine
        .cancel_render(JobRequest {
            job_id: first.job_id.clone(),
        })
        .unwrap();
    assert_eq!(stopping.state, JobState::Running);
    assert!(stopping.cancellation_requested);
    drop(lane);
    assert_eq!(wait(&engine, &first, true).state, JobState::Cancelled);
    assert!(!root.join("first.mp4").exists());
    assert!(!root.join("queued.mp4").exists());
    assert_eq!(engine.job_usage().unwrap().snapshot_bytes, 0);
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn byte_reservations_and_terminal_record_eviction_are_bounded() {
    let root = sandbox();
    let limits = AgentLimits {
        max_registry_bytes: jobs::RECORD_BYTES,
        ..AgentLimits::default()
    };
    let engine = Engine::open(&root, limits).unwrap();
    add(&engine, 1);
    let lease = engine.registry.reserve_snapshot().unwrap();
    assert_eq!(
        engine
            .inspect_project(ProjectRequest {
                scene: "scene.json".into()
            })
            .unwrap_err()
            .code,
        ErrorCode::Capacity
    );
    drop(lease);
    assert_eq!(engine.job_usage().unwrap().snapshot_bytes, 0);
    let first = engine.render_video(request("first.mp4")).unwrap();
    assert_eq!(wait(&engine, &first, true).state, JobState::Completed);
    let second = engine.render_video(request("second.mp4")).unwrap();
    assert_eq!(wait(&engine, &second, true).state, JobState::Completed);
    assert_eq!(
        engine
            .get_render_status(JobRequest {
                job_id: first.job_id
            })
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    let usage = engine.job_usage().unwrap();
    assert_eq!(usage.retained_records, 1);
    assert_eq!(usage.reserved_record_bytes, jobs::RECORD_BYTES);
    assert_eq!(fs::read_dir(root.join(".rve/jobs")).unwrap().count(), 1);
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn racing_export_destination_is_preserved_and_failure_is_terminal() {
    let root = sandbox();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    add(&engine, 2);
    let lane = lock(&engine.render_lane).unwrap();
    let job = engine.render_video(request("race.mp4")).unwrap();
    wait(&engine, &job, false);
    fs::write(root.join("race.mp4"), b"concurrent owner").unwrap();
    drop(lane);
    assert_eq!(wait(&engine, &job, true).state, JobState::Failed);
    assert_eq!(
        fs::read(root.join("race.mp4")).unwrap(),
        b"concurrent owner"
    );
    assert_eq!(engine.job_usage().unwrap().snapshot_bytes, 0);
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn live_progress_cancel_cleans_actual_encoder_staging() {
    let root = sandbox();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    add(&engine, 60_000);
    let job = engine.render_video(request("cancelled.mp4")).unwrap();
    let started = Instant::now();
    loop {
        let current = status(&engine, &job);
        if current.progress.frames_encoded >= 2 {
            break;
        }
        assert!(
            !current.state.is_terminal(),
            "job unexpectedly ended: {:?}",
            current.error
        );
        assert!(started.elapsed() < Duration::from_secs(30));
        thread::sleep(Duration::from_millis(5));
    }
    engine
        .cancel_render(JobRequest {
            job_id: job.job_id.clone(),
        })
        .unwrap();
    let done = wait(&engine, &job, true);
    assert_eq!(done.state, JobState::Cancelled);
    assert!(done.progress.frames_encoded >= 2);
    assert!(!root.join("cancelled.mp4").exists());
    assert!(fs::read_dir(&root).unwrap().all(|item| {
        !item
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".partial")
    }));
    assert_eq!(engine.job_usage().unwrap().snapshot_bytes, 0);
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn restart_caps_record_bytes_rejects_symlinks_and_reclaims_only_owned_partials() {
    let root = sandbox();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    drop(engine);
    let jobs = root.join(".rve/jobs");
    let owned = jobs.join(".0123456789abcdef0123456789abcdef.json.123-0.write.partial");
    fs::write(&owned, b"interrupted status publication").unwrap();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    assert!(!owned.exists());
    drop(engine);
    let unknown = jobs.join("not-owned.partial");
    fs::write(&unknown, b"preserve unknown data").unwrap();
    assert_eq!(
        Engine::open(&root, AgentLimits::default())
            .err()
            .unwrap()
            .code,
        ErrorCode::InvalidRequest
    );
    assert!(unknown.exists());
    fs::remove_file(&unknown).unwrap();
    let record = jobs.join("0123456789abcdef0123456789abcdef.json");
    let file = fs::File::create_new(&record).unwrap();
    file.set_len(jobs::RECORD_BYTES + 1).unwrap();
    drop(file);
    assert_eq!(
        Engine::open(&root, AgentLimits::default())
            .err()
            .unwrap()
            .code,
        ErrorCode::Capacity
    );
    fs::remove_file(&record).unwrap();
    #[cfg(unix)]
    {
        let outside = root.join("outside.json");
        fs::write(&outside, b"preserve target").unwrap();
        std::os::unix::fs::symlink(&outside, &record).unwrap();
        assert_eq!(
            Engine::open(&root, AgentLimits::default())
                .err()
                .unwrap()
                .code,
            ErrorCode::UnsafePath
        );
        assert_eq!(fs::read(outside).unwrap(), b"preserve target");
    }
    fs::remove_dir_all(root).unwrap();
}

#[cfg(all(feature = "gpu", target_os = "macos"))]
#[test]
fn actual_metal_preview_and_job_use_the_shared_render_lane() {
    let root = sandbox();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    add(&engine, 2);
    let preview = engine
        .preview_frame(PreviewFrame {
            scene: "scene.json".into(),
            frame: 0,
            output: "metal.png".into(),
            backend: RenderBackend::Gpu,
            cache: false,
        })
        .unwrap();
    assert!(
        preview
            .gpu_adapter
            .as_deref()
            .is_some_and(|adapter| adapter.contains("Metal"))
    );
    let mut render = request("metal.mp4");
    render.backend = RenderBackend::Gpu;
    let job = engine.render_video(render).unwrap();
    let done = wait(&engine, &job, true);
    assert_eq!(done.state, JobState::Completed, "{:?}", done.error);
    assert_eq!(done.backend, RenderBackend::Gpu);
    assert_eq!(sample_count(&fs::read(root.join("metal.mp4")).unwrap()), 2);
    assert_eq!(engine.job_usage().unwrap().snapshot_bytes, 0);
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "subprocess helper invoked by restart_detects_real_process_loss_without_fake_resume"]
fn crash_child() {
    let root = PathBuf::from(std::env::var_os("RVE_AGENT_CRASH_ROOT").expect("helper root"));
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    add(&engine, 60_000);
    let job = engine.render_video(request("unfinished.mp4")).unwrap();
    let started = Instant::now();
    loop {
        let current = status(&engine, &job);
        if current.progress.frames_encoded >= 1 && !current.state.is_terminal() {
            // Exit bypasses Rust Drop: this is actual owner loss during an actual AV1 encode.
            std::process::exit(0);
        }
        assert!(started.elapsed() < Duration::from_secs(30));
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn restart_detects_real_process_loss_without_fake_resume() {
    let root = sandbox();
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "tests::crash_child", "--ignored", "--nocapture"])
        .env("RVE_AGENT_CRASH_ROOT", &root)
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "child: {}",
        String::from_utf8_lossy(&child.stderr)
    );
    let record = fs::read_dir(root.join(".rve/jobs"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let previous = jobs::decode_record(&fs::read(&record).unwrap()).unwrap();
    assert_eq!(previous.state, JobState::Running);
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    let recovered = engine
        .get_render_status(JobRequest {
            job_id: previous.job_id,
        })
        .unwrap();
    assert_eq!(recovered.state, JobState::Interrupted);
    assert_eq!(recovered.error.unwrap().code, ErrorCode::Interrupted);
    assert_eq!(engine.job_usage().unwrap().active_jobs, 0);
    assert_eq!(engine.job_usage().unwrap().snapshot_bytes, 0);
    assert!(!root.join("unfinished.mp4").exists());
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn uncached_frame_source_matches_cached_pixels_without_creating_cache() {
    use rve_media::FrameSource;
    let root = sandbox();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    add(&engine, 4);
    let snapshot = engine.capture(std::path::Path::new("scene.json")).unwrap();
    let project = &snapshot.project;
    let mut direct =
        export_cache::CachedFrameSource::uncached(project, rve_render::Backend::Cpu).unwrap();
    let first = direct.frame(&project.scene, 0).unwrap();
    let repeated = direct.frame(&project.scene, 0).unwrap();
    assert_eq!(first.rgba, repeated.rgba);
    let stats = direct.source_stats();
    assert_eq!(stats.frames_requested, 2);
    assert_eq!(stats.rendered_output_frames, 2);
    assert_eq!((stats.cache_hits, stats.cache_misses), (0, 0));
    assert!(!root.join(".rve/cache").exists());
    assert!(direct.cache_key(0).is_err());
    let mut cached = export_cache::CachedFrameSource::new(
        project,
        rve_render::Backend::Cpu,
        export_cache::EXPORT_CACHE_BYTES,
    )
    .unwrap();
    assert_eq!(cached.frame(&project.scene, 0).unwrap().rgba, first.rgba);
    assert_eq!(cached.frame(&project.scene, 0).unwrap().rgba, first.rgba);
    assert_eq!(
        (
            cached.source_stats().cache_hits,
            cached.source_stats().cache_misses
        ),
        (1, 1)
    );
    drop(cached);
    drop(direct);
    drop(snapshot);
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}
