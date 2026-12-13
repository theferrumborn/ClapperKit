// Actual lossless-cache reuse, independent re-encode checks and process-exit/resume evidence.
use super::*;
use rve_media::FrameSource;
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

fn sandbox() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "recovery-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
    fs::create_dir(&root).unwrap();
    root
}

fn scene(frames: u64) -> Scene {
    serde_json::from_value(json!({"schema_version":2,"name":"original recovery study","width":64,"height":64,
        "fps":{"numerator":60000,"denominator":1001},"duration_frames":frames,"background":[0.03,0.05,0.08,1],"fonts":[],
        "layers":[{"id":"moving","content":{"type":"circle","radius":8},"color":[0.8,0.2,0.1,1],"transform":{"y":20},
            "animations":[{"property":"x","keyframes":[{"frame":0,"value":12},{"frame":frames-1,"value":44}]}]},
            {"id":"later","start_frame":2,"content":{"type":"rect","width":8,"height":8},"color":[0.1,0.3,0.9,1],"transform":{"x":40,"y":40}}]})).unwrap()
}

fn add(engine: &Engine, frames: u64) {
    engine
        .add_scene(AddScene {
            scene: "scene.json".into(),
            document: scene(frames),
        })
        .unwrap();
}

fn request(output: &str) -> RenderVideo {
    serde_json::from_value(json!({"scene":"scene.json","output":output})).unwrap()
}

fn wait(engine: &Engine, id: &str) -> JobStatus {
    let started = Instant::now();
    loop {
        let status = engine
            .get_render_status(JobRequest { job_id: id.into() })
            .unwrap();
        if status.state.is_terminal() {
            return status;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "job did not finish: {:?}",
            status.error
        );
        thread::sleep(Duration::from_millis(5));
    }
}

fn samples(mut bytes: &[u8]) -> u32 {
    let mut count = 0;
    while !bytes.is_empty() {
        assert!(bytes.len() >= 8);
        let size = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
        assert!((8..=bytes.len()).contains(&size));
        match &bytes[4..8] {
            b"moof" | b"traf" => count += samples(&bytes[8..size]),
            b"trun" => count += u32::from_be_bytes(bytes[12..16].try_into().unwrap()),
            _ => {}
        }
        bytes = &bytes[size..];
    }
    count
}

#[test]
fn engine_renders_scene20_from_exact_bytes_and_keeps_scene19_legacy_parser() {
    let root = sandbox();
    let mut value = scene(4);
    // This decimal has a known legacy parser round-trip difference.
    value.layers[0].transform.x = f64::from_bits(100_000_000_f64.to_bits() - 1);
    value.schema_version = 20;
    value.validate().unwrap();
    let bytes = serde_json::to_vec(&value).unwrap();
    fs::write(root.join("scene.json"), &bytes).unwrap();
    let exact = Project::open(&root.join("scene.json")).unwrap();
    assert_eq!(
        exact.scene.layers[0].transform.x.to_bits(),
        value.layers[0].transform.x.to_bits()
    );
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    // The frozen transport-neutral dispatch remains unavailable for newer schemas.
    assert_eq!(
        engine.render_video(request("frozen.mp4")).unwrap_err().code,
        ErrorCode::InvalidScene
    );
    assert_eq!(
        engine
            .dispatch(
                "render_video",
                json!({"scene":"scene.json","output":"dispatch.mp4"})
            )
            .unwrap_err()
            .code,
        ErrorCode::InvalidScene
    );
    let job = engine
        .render_video_cli(request("exact.mp4"), false)
        .unwrap();
    let done = wait(&engine, &job.job_id);
    assert_eq!(done.state, JobState::Completed, "{:?}", done.error);
    assert_eq!(done.content_hash, exact.content_hash);
    assert_eq!(samples(&fs::read(root.join("exact.mp4")).unwrap()), 4);
    drop(engine);

    // Schema19 remains on the original serde_json number decoding path.
    value.schema_version = 19;
    let legacy_bytes = serde_json::to_vec(&value).unwrap();
    let serde_legacy: Scene = serde_json::from_slice(&legacy_bytes).unwrap();
    let byte_legacy = rve_scene::parse_scene_bytes(&legacy_bytes).unwrap();
    assert_eq!(
        serde_legacy.layers[0].transform.x.to_bits(),
        byte_legacy.layers[0].transform.x.to_bits()
    );
    fs::write(root.join("scene.json"), legacy_bytes).unwrap();
    let legacy = Project::open(&root.join("scene.json")).unwrap();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    assert_eq!(
        engine.render_video(request("frozen.mp4")).unwrap_err().code,
        ErrorCode::InvalidScene
    );
    assert_eq!(
        engine
            .dispatch(
                "render_video",
                json!({"scene":"scene.json","output":"dispatch.mp4"})
            )
            .unwrap_err()
            .code,
        ErrorCode::InvalidScene
    );
    let job = engine
        .render_video_cli(request("legacy.mp4"), false)
        .unwrap();
    let done = wait(&engine, &job.job_id);
    assert_eq!(done.state, JobState::Completed, "{:?}", done.error);
    assert_eq!(done.content_hash, legacy.content_hash);
    assert_eq!(samples(&fs::read(root.join("legacy.mp4")).unwrap()), 4);
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cli_scene_admission_rejects_malformed_oversized_and_cancelled_before_job() {
    let root = sandbox();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    // Duplicate schema keys must not choose a different decoder or submit a job.
    fs::write(
        root.join("scene.json"),
        br#"{"schema_version":20,"schema_version":19}"#,
    )
    .unwrap();
    assert_eq!(
        engine
            .render_video_cli(request("invalid.mp4"), false)
            .unwrap_err()
            .code,
        ErrorCode::InvalidScene
    );
    assert!(!root.join("invalid.mp4").exists());

    let limit = ResourceLimits::default().max_scene_bytes as usize;
    fs::write(root.join("scene.json"), vec![b' '; limit + 1]).unwrap();
    assert_eq!(
        engine
            .render_video_cli(request("oversized.mp4"), false)
            .unwrap_err()
            .code,
        ErrorCode::Capacity
    );
    assert!(!root.join("oversized.mp4").exists());

    let mut value = scene(4);
    value.schema_version = 20;
    fs::write(root.join("scene.json"), serde_json::to_vec(&value).unwrap()).unwrap();
    fs::write(root.join("occupied.mp4"), b"existing output").unwrap();
    assert_eq!(
        engine
            .render_video_cli(request("occupied.mp4"), false)
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    assert_eq!(
        fs::read(root.join("occupied.mp4")).unwrap(),
        b"existing output"
    );
    let error = engine
        .render_video_cli_cancellable(request("cancelled.mp4"), || true, false)
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Cancelled);
    assert!(!root.join("cancelled.mp4").exists());
    let mut escaped = request("escape.mp4");
    escaped.scene = "../outside.json".into();
    assert_eq!(
        engine.render_video_cli(escaped, false).unwrap_err().code,
        ErrorCode::UnsafePath
    );
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn verified_source_reuses_only_effective_dependencies_and_recomputes_corruption() {
    let root = sandbox();
    fs::write(
        root.join("scene.json"),
        serde_json::to_vec(&scene(4)).unwrap(),
    )
    .unwrap();
    let original = Project::open(&root.join("scene.json")).unwrap();
    let mut source = export_cache::CachedFrameSource::new(
        &original,
        rve_render::Backend::Cpu,
        export_cache::EXPORT_CACHE_BYTES,
    )
    .unwrap();
    let first = source.frame(&original.scene, 0).unwrap();
    assert!(source.frame(&original.scene, 0).unwrap().rgba == first.rgba);
    source.frame(&original.scene, 3).unwrap();
    assert_eq!(source.source_stats().cache_hits, 1);
    assert_eq!(source.source_stats().cache_misses, 2);
    let mut changed = original.scene.clone();
    changed.layers[1].color = [0.1, 0.9, 0.3, 1.0];
    fs::write(
        root.join("scene.json"),
        serde_json::to_vec(&changed).unwrap(),
    )
    .unwrap();
    let changed = Project::open(&root.join("scene.json")).unwrap();
    assert_ne!(changed.content_hash, original.content_hash);
    let mut updated = export_cache::CachedFrameSource::new(
        &changed,
        rve_render::Backend::Cpu,
        export_cache::EXPORT_CACHE_BYTES,
    )
    .unwrap();
    updated.frame(&changed.scene, 0).unwrap();
    updated.frame(&changed.scene, 3).unwrap();
    assert_eq!(
        updated.source_stats().cache_hits,
        1,
        "inactive-layer edit must preserve frame zero"
    );
    assert_eq!(
        updated.source_stats().cache_misses,
        1,
        "active changed layer must invalidate its frame"
    );
    let path = root
        .join(".rve/cache")
        .join(format!("{}.rgba", updated.cache_key(0).unwrap()));
    let mut bytes = fs::read(&path).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&path, bytes).unwrap();
    let mut checked = export_cache::CachedFrameSource::new(
        &changed,
        rve_render::Backend::Cpu,
        export_cache::EXPORT_CACHE_BYTES,
    )
    .unwrap();
    assert!(
        checked.frame(&changed.scene, 0).unwrap().rgba == first.rgba,
        "corruption must rerender the real CPU frame"
    );
    assert_eq!(checked.source_stats().cache_hits, 0);
    assert_eq!(checked.source_stats().cache_misses, 1);
    drop((source, updated, checked));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn resumed_source_preserves_unrequested_tail_without_changing_pixels() {
    let root = sandbox();
    fs::write(
        root.join("scene.json"),
        serde_json::to_vec(&scene(4)).unwrap(),
    )
    .unwrap();
    let project = Project::open(&root.join("scene.json")).unwrap();
    let budget = 2 * (64 * 64 * 4 + 48);
    let mut initial =
        export_cache::CachedFrameSource::new(&project, rve_render::Backend::Cpu, budget).unwrap();
    let expected: Vec<_> = (0..4)
        .map(|i| initial.frame(&project.scene, i).unwrap().rgba)
        .collect();
    drop(initial);
    // Early misses must not evict the two retained tail frames before their first lookup.
    let mut resumed = export_cache::CachedFrameSource::with_recovery_preservation(
        &project,
        rve_render::Backend::Cpu,
        budget,
    )
    .unwrap();
    for (i, pixels) in expected.iter().enumerate() {
        assert_eq!(
            &resumed.frame(&project.scene, i as u64).unwrap().rgba,
            pixels
        );
    }
    assert_eq!(resumed.source_stats().cache_hits, 2);
    assert_eq!(resumed.source_stats().cache_misses, 2);
    drop(resumed);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn recovery_normalizes_uppercase_hint_before_first_lookup() {
    let root = sandbox();
    fs::write(
        root.join("scene.json"),
        serde_json::to_vec(&scene(4)).unwrap(),
    )
    .unwrap();
    let project = Project::open(&root.join("scene.json")).unwrap();
    let budget = 64 * 64 * 4 + 48;
    let mut initial =
        export_cache::CachedFrameSource::new(&project, rve_render::Backend::Cpu, budget).unwrap();
    let original = initial.frame(&project.scene, 3).unwrap();
    let original_key = initial.cache_key(3).unwrap();
    let uppercase_key = original_key.to_ascii_uppercase();
    assert_ne!(original_key, uppercase_key);
    drop(initial);

    // Re-create the same record with uppercase spelling on either filesystem type.
    fs::remove_file(root.join(".rve/cache").join(format!("{original_key}.rgba"))).unwrap();
    let cache = rve_project::FrameCache::new(&root, budget).unwrap();
    cache.store(&uppercase_key, &original).unwrap();
    let mut resumed = export_cache::CachedFrameSource::with_recovery_preservation(
        &project,
        rve_render::Backend::Cpu,
        budget,
    )
    .unwrap();
    assert_eq!(
        resumed.frame(&project.scene, 3).unwrap().rgba,
        original.rgba
    );
    // The consumed hint cannot block a subsequent miss from being cached.
    let next = resumed.frame(&project.scene, 0).unwrap();
    let next_key = resumed.cache_key(0).unwrap();
    assert_eq!(
        cache.load(&next_key, 64, 64).unwrap().unwrap().rgba,
        next.rgba
    );
    drop((cache, resumed));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn batched_recovery_preserves_unread_tail_under_full_quota() {
    let root = sandbox();
    fs::write(
        root.join("scene.json"),
        serde_json::to_vec(&scene(4)).unwrap(),
    )
    .unwrap();
    let project = Project::open(&root.join("scene.json")).unwrap();
    let budget = 2 * (64 * 64 * 4 + 48);
    let mut initial =
        export_cache::CachedFrameSource::new(&project, rve_render::Backend::Cpu, budget).unwrap();
    let expected: Vec<_> = (0..4)
        .map(|i| initial.frame(&project.scene, i).unwrap().rgba)
        .collect();
    drop(initial);
    let mut resumed = export_cache::CachedFrameSource::with_recovery_preservation_batch(
        &project,
        rve_render::Backend::Cpu,
        budget,
        2,
    )
    .unwrap();
    // Two early misses fill the pending batch; it cannot evict the unread tail.
    for (index, pixels) in expected.iter().enumerate() {
        assert_eq!(
            &resumed.frame(&project.scene, index as u64).unwrap().rgba,
            pixels
        );
    }
    resumed.flush_cache().unwrap();
    assert_eq!(resumed.source_stats().cache_hits, 2);
    assert_eq!(resumed.source_stats().cache_misses, 2);
    drop(resumed);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn batched_recovery_keeps_a_recent_miss_when_only_one_slot_is_free() {
    let root = sandbox();
    fs::write(
        root.join("scene.json"),
        serde_json::to_vec(&scene(4)).unwrap(),
    )
    .unwrap();
    let project = Project::open(&root.join("scene.json")).unwrap();
    let budget = 3 * (64 * 64 * 4 + 48);
    let mut initial =
        export_cache::CachedFrameSource::new(&project, rve_render::Backend::Cpu, budget).unwrap();
    let tail: Vec<_> = (2..4)
        .map(|index| initial.frame(&project.scene, index).unwrap().rgba)
        .collect();
    drop(initial);
    let mut resumed = export_cache::CachedFrameSource::with_recovery_preservation_batch(
        &project,
        rve_render::Backend::Cpu,
        budget,
        2,
    )
    .unwrap();
    // Two missing frames cannot fit together beside the two protected frames.
    resumed.frame(&project.scene, 0).unwrap();
    let newest = resumed.frame(&project.scene, 1).unwrap();
    let cache = rve_project::FrameCache::new(&root, budget).unwrap();
    let key = resumed.cache_key(1).unwrap();
    assert_eq!(cache.load(&key, 64, 64).unwrap().unwrap().rgba, newest.rgba);
    for (index, pixels) in (2..4).zip(tail) {
        assert_eq!(resumed.frame(&project.scene, index).unwrap().rgba, pixels);
    }
    assert_eq!(resumed.source_stats().cache_hits, 2);
    drop((cache, resumed));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn recovery_hint_rejects_corrupt_payload_and_rerenders() {
    let root = sandbox();
    fs::write(
        root.join("scene.json"),
        serde_json::to_vec(&scene(4)).unwrap(),
    )
    .unwrap();
    let project = Project::open(&root.join("scene.json")).unwrap();
    let budget = 2 * (64 * 64 * 4 + 48);
    let mut initial =
        export_cache::CachedFrameSource::new(&project, rve_render::Backend::Cpu, budget).unwrap();
    let expected: Vec<_> = (0..4)
        .map(|i| initial.frame(&project.scene, i).unwrap().rgba)
        .collect();
    let corrupt_key = initial.cache_key(3).unwrap();
    drop(initial);
    // The file retains its length but cannot pass the payload checksum.
    let path = root.join(".rve/cache").join(format!("{corrupt_key}.rgba"));
    let mut bytes = fs::read(&path).unwrap();
    bytes[48] ^= 1;
    fs::write(path, bytes).unwrap();
    let mut resumed = export_cache::CachedFrameSource::with_recovery_preservation(
        &project,
        rve_render::Backend::Cpu,
        budget,
    )
    .unwrap();
    for (i, pixels) in expected.iter().enumerate() {
        assert_eq!(
            &resumed.frame(&project.scene, i as u64).unwrap().rgba,
            pixels
        );
    }
    assert_eq!(resumed.source_stats().cache_hits, 1);
    assert_eq!(resumed.source_stats().cache_misses, 3);
    drop(resumed);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn bounded_cache_eviction_rerenders_frames_without_retaining_a_movie() {
    let root = sandbox();
    fs::write(
        root.join("scene.json"),
        serde_json::to_vec(&scene(4)).unwrap(),
    )
    .unwrap();
    let project = Project::open(&root.join("scene.json")).unwrap();
    let budget = 64 * 64 * 4 + 48;
    let mut source =
        export_cache::CachedFrameSource::new(&project, rve_render::Backend::Cpu, budget).unwrap();
    let first = source.frame(&project.scene, 0).unwrap();
    source.frame(&project.scene, 1).unwrap();
    assert!(source.frame(&project.scene, 0).unwrap().rgba == first.rgba);
    assert_eq!(source.source_stats().cache_misses, 3);
    assert_eq!(source.source_stats().cache_hits, 0);
    // The quota covers published payloads, not the staging directory or lock metadata.
    let payloads: Vec<_> = fs::read_dir(root.join(".rve/cache"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "rgba")
        })
        .collect();
    assert_eq!(payloads.len(), 1);
    let bytes: u64 = payloads
        .iter()
        .map(|path| fs::symlink_metadata(path).unwrap())
        .map(|metadata| {
            assert!(metadata.is_file() && !metadata.file_type().is_symlink());
            metadata.len()
        })
        .sum();
    assert!(bytes <= budget);
    drop(source);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn opt_in_cache_batch_reuses_pending_keys_and_flushes_the_last_partial_batch() {
    let root = sandbox();
    fs::write(
        root.join("scene.json"),
        serde_json::to_vec(&scene(4)).unwrap(),
    )
    .unwrap();
    let project = Project::open(&root.join("scene.json")).unwrap();
    let mut source = export_cache::CachedFrameSource::with_batch(
        &project,
        rve_render::Backend::Cpu,
        export_cache::EXPORT_CACHE_BYTES,
        3,
    )
    .unwrap();
    let key0 = source.cache_key(0).unwrap();
    let key1 = source.cache_key(1).unwrap();
    let key2 = source.cache_key(2).unwrap();
    let cache_dir = root.join(".rve/cache");
    let cached = |key: &str| cache_dir.join(format!("{key}.rgba"));
    let first = source.frame(&project.scene, 0).unwrap();
    assert!(!cached(&key0).exists());
    // Duplicate effective keys hit pending memory rather than producing duplicate entries.
    assert_eq!(source.frame(&project.scene, 0).unwrap(), first);
    assert_eq!(source.source_stats().cache_hits, 1);
    source.frame(&project.scene, 1).unwrap();
    assert!(!cached(&key1).exists());
    source.frame(&project.scene, 2).unwrap();
    assert!(cached(&key0).exists() && cached(&key1).exists() && cached(&key2).exists());
    let key3 = source.cache_key(3).unwrap();
    source.frame(&project.scene, 3).unwrap();
    assert!(!cached(&key3).exists());
    source.flush_cache().unwrap();
    assert!(cached(&key3).exists());
    drop(source);
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn opt_in_cache_batch_propagates_flush_error_and_preserves_pending_frames() {
    use std::os::unix::fs::symlink;
    let root = sandbox();
    fs::write(
        root.join("scene.json"),
        serde_json::to_vec(&scene(4)).unwrap(),
    )
    .unwrap();
    let project = Project::open(&root.join("scene.json")).unwrap();
    let mut source = export_cache::CachedFrameSource::with_batch(
        &project,
        rve_render::Backend::Cpu,
        export_cache::EXPORT_CACHE_BYTES,
        4,
    )
    .unwrap();
    let original = source.frame(&project.scene, 0).unwrap();
    let lock = root.join(".rve/cache/.write.lock");
    symlink(root.join("scene.json"), &lock).unwrap();
    assert!(source.flush_cache().is_err());
    assert_eq!(source.frame(&project.scene, 0).unwrap(), original);
    fs::remove_file(lock).unwrap();
    source.flush_cache().unwrap();
    assert!(
        root.join(".rve/cache")
            .join(format!("{}.rgba", source.cache_key(0).unwrap()))
            .exists()
    );
    drop(source);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn opt_in_cache_batch_preserves_oversized_frame_skip() {
    let root = sandbox();
    fs::write(
        root.join("scene.json"),
        serde_json::to_vec(&scene(4)).unwrap(),
    )
    .unwrap();
    let project = Project::open(&root.join("scene.json")).unwrap();
    let mut source =
        export_cache::CachedFrameSource::with_batch(&project, rve_render::Backend::Cpu, 64, 4)
            .unwrap();
    source.frame(&project.scene, 0).unwrap();
    source.flush_cache().unwrap();
    assert!(
        !root
            .join(".rve/cache")
            .join(format!("{}.rgba", source.cache_key(0).unwrap()))
            .exists()
    );
    drop(source);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn opt_in_cache_batch_drop_discards_only_unpublished_cache() {
    let root = sandbox();
    fs::write(
        root.join("scene.json"),
        serde_json::to_vec(&scene(4)).unwrap(),
    )
    .unwrap();
    let project = Project::open(&root.join("scene.json")).unwrap();
    let mut source = export_cache::CachedFrameSource::with_batch(
        &project,
        rve_render::Backend::Cpu,
        export_cache::EXPORT_CACHE_BYTES,
        3,
    )
    .unwrap();
    // A full batch survives; an interrupted partial batch is safe to recompute.
    for index in 0..3 {
        source.frame(&project.scene, index).unwrap();
    }
    let unpublished = source.cache_key(3).unwrap();
    source.frame(&project.scene, 3).unwrap();
    drop(source);
    let cache = FrameCache::new(&root, export_cache::EXPORT_CACHE_BYTES).unwrap();
    assert!(cache.load(&unpublished, 64, 64).unwrap().is_none());
    let mut reopened = export_cache::CachedFrameSource::with_batch(
        &project,
        rve_render::Backend::Cpu,
        export_cache::EXPORT_CACHE_BYTES,
        3,
    )
    .unwrap();
    reopened.frame(&project.scene, 0).unwrap();
    reopened.frame(&project.scene, 3).unwrap();
    assert_eq!(reopened.source_stats().cache_hits, 1);
    assert_eq!(reopened.source_stats().cache_misses, 1);
    drop(reopened);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn opt_in_cache_batch_last_progress_cancellation_does_not_publish_pending_cache_or_movie() {
    for pipeline in [false, true] {
        let root = sandbox();
        fs::write(
            root.join("scene.json"),
            serde_json::to_vec(&scene(3)).unwrap(),
        )
        .unwrap();
        let project = Project::open(&root.join("scene.json")).unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let output = root.join("movie.mp4");
        let result = bundle::export_bundle_with_cache_pipeline_and_batch(
            &project,
            &output,
            None,
            rve_render::Backend::Cpu,
            &rve_media::ExportOptions::default(),
            true,
            pipeline,
            8,
            &cancel,
            |progress| {
                // Exercise cancellation at the latest externally observable progress callback.
                if progress.frames_encoded == progress.total_frames {
                    cancel.store(true, Ordering::Release);
                }
            },
        );
        assert!(result.is_err());
        assert!(!output.exists());
        let cache_dir = root.join(".rve/cache");
        assert_eq!(
            fs::read_dir(cache_dir)
                .unwrap()
                .filter_map(Result::ok)
                .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "rgba"))
                .count(),
            0
        );
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn incremental_job_reencodes_every_sample_and_reports_two_unaffected_cache_hits() {
    let root = sandbox();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    add(&engine, 4);
    let first = engine.render_video(request("first.mp4")).unwrap();
    let first = wait(&engine, &first.job_id);
    assert_eq!(first.state, JobState::Completed, "{:?}", first.error);
    assert_eq!(first.stats.unwrap().cache_misses, 4);
    let info = engine
        .inspect_project(ProjectRequest {
            scene: "scene.json".into(),
        })
        .unwrap();
    let mut changed = Project::open(&root.join("scene.json")).unwrap().scene;
    changed.layers[1].color = [0.1, 0.9, 0.3, 1.0];
    engine
        .update_scene(UpdateScene {
            scene: "scene.json".into(),
            expected_hash: info.content_hash,
            document: changed,
        })
        .unwrap();
    let second = engine.render_video(request("second.mp4")).unwrap();
    let second = wait(&engine, &second.job_id);
    assert_eq!(second.state, JobState::Completed, "{:?}", second.error);
    let stats = second.stats.unwrap();
    assert_eq!(stats.cache_hits, 2);
    assert_eq!(stats.cache_misses, 2);
    assert_eq!(stats.frames_submitted, 4);
    assert_eq!(stats.frames_encoded, 4);
    assert_eq!(samples(&fs::read(root.join("second.mp4")).unwrap()), 4);
    eprintln!(
        "incremental evidence: {}",
        json!({"encoded_samples":4,"cache_hits":stats.cache_hits,"cache_misses":stats.cache_misses,"full_reencode":true})
    );
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn temporal_subsamples_keep_one_encoded_sample_per_output_frame_and_warm_reencode() {
    let root = sandbox();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    let mut document = serde_json::to_value(scene(8)).unwrap();
    document["schema_version"] = json!(10);
    document["output"] = json!({"temporal":{"type":"motion_blur","samples":4,
        "shutter":{"numerator":1,"denominator":1},"boundary":"clamp"}});
    engine
        .add_scene(AddScene {
            scene: "scene.json".into(),
            document: serde_json::from_value(document).unwrap(),
        })
        .unwrap();
    let first = engine.render_video(request("temporal-first.mp4")).unwrap();
    let first = wait(&engine, &first.job_id);
    assert_eq!(first.state, JobState::Completed, "{:?}", first.error);
    let first = first.stats.unwrap();
    // Four shutter samples are internal float work, never four extra rav1e/container frames.
    assert_eq!(first.frames_submitted, 8);
    assert_eq!(first.frames_encoded, 8);
    assert_eq!(first.cache_misses, 8);
    assert_eq!(first.rendered_output_frames, 8);
    assert_eq!(first.temporal_samples_rendered, 32);
    assert_eq!(first.gpu_readbacks, 0);
    assert!(first.max_temporal_buffer_bytes >= 64 * 64 * 16);
    assert!(first.max_prepared_metadata_bytes > 0);
    assert_eq!(
        samples(&fs::read(root.join("temporal-first.mp4")).unwrap()),
        8
    );
    let second = engine.render_video(request("temporal-repeat.mp4")).unwrap();
    let second = wait(&engine, &second.job_id);
    assert_eq!(second.state, JobState::Completed, "{:?}", second.error);
    let second = second.stats.unwrap();
    assert_eq!(second.cache_hits, 8);
    assert_eq!(second.cache_misses, 0);
    assert_eq!(second.rendered_output_frames, 0);
    assert_eq!(second.temporal_samples_rendered, 0);
    assert_eq!(second.gpu_readbacks, 0);
    assert_eq!(second.max_temporal_buffer_bytes, 0);
    assert!(
        second.max_prepared_metadata_bytes > 0,
        "warm hits must still admit all sample metadata"
    );
    assert_eq!(second.frames_submitted, 8);
    assert_eq!(second.frames_encoded, 8);
    assert_eq!(
        samples(&fs::read(root.join("temporal-repeat.mp4")).unwrap()),
        8
    );
    assert_eq!(
        fs::read(root.join("temporal-first.mp4")).unwrap(),
        fs::read(root.join("temporal-repeat.mp4")).unwrap()
    );
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "real process-loss helper invoked by resume tests"]
fn resume_child() {
    let root = PathBuf::from(std::env::var_os("RVE_RESUME_ROOT").unwrap());
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    add(&engine, 256);
    let mut request = request("resumed.mp4");
    request.options.frame_cache = std::env::var_os("RVE_RESUME_UNCACHED").is_none();
    // Exercise persistence of the opt-in pipeline in the uncached crash path.
    request.options.pipeline = !request.options.frame_cache;
    let job = engine.render_video(request).unwrap();
    let started = Instant::now();
    loop {
        let status = engine
            .get_render_status(JobRequest {
                job_id: job.job_id.clone(),
            })
            .unwrap();
        if status.progress.frames_encoded >= 32 && !status.state.is_terminal() {
            assert!(
                status
                    .checkpoint
                    .as_ref()
                    .unwrap()
                    .source_identity
                    .is_some()
            );
            std::process::exit(0); // Bypass all Drop cleanup while a real encoded stream is incomplete.
        }
        assert!(started.elapsed() < Duration::from_secs(30));
        thread::sleep(Duration::from_millis(2));
    }
}

fn crash_with_mode(root: &Path, uncached: bool) -> (PathBuf, JobStatus) {
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    if uncached {
        command.env("RVE_RESUME_UNCACHED", "1");
    } else {
        command.env_remove("RVE_RESUME_UNCACHED");
    }
    let child = command
        .args([
            "--exact",
            "recovery_tests::resume_child",
            "--ignored",
            "--nocapture",
        ])
        .env("RVE_RESUME_ROOT", root)
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stderr)
    );
    let path = fs::read_dir(root.join(".rve/jobs"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let previous = jobs::decode_record(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(previous.state, JobState::Running);
    assert!(previous.checkpoint.as_ref().unwrap().frames_requested >= 30);
    assert!(!root.join("resumed.mp4").exists());
    (path, previous)
}

fn crash(root: &Path) -> (PathBuf, JobStatus) {
    crash_with_mode(root, false)
}

#[test]
fn interrupted_uncached_job_resumes_without_cache_and_reencodes_every_frame() {
    let root = sandbox();
    let (_, previous) = crash_with_mode(&root, true);
    assert!(!previous.options.frame_cache);
    assert!(previous.options.pipeline);
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    let mut resume = request("resumed.mp4");
    resume.resume_job_id = Some(previous.job_id.clone());
    // The prior cache policy is part of the verified resume settings.
    assert_eq!(
        engine.render_video(resume.clone()).unwrap_err().code,
        ErrorCode::Conflict
    );
    resume.options.frame_cache = false;
    assert_eq!(
        engine.render_video(resume.clone()).unwrap_err().code,
        ErrorCode::Conflict
    );
    resume.options.pipeline = true;
    let resumed = engine.render_video(resume).unwrap();
    let done = wait(&engine, &resumed.job_id);
    assert_eq!(done.state, JobState::Completed, "{:?}", done.error);
    assert!(done.options.pipeline);
    let stats = done.stats.unwrap();
    assert_eq!((stats.cache_hits, stats.cache_misses), (0, 0));
    assert_eq!((stats.frames_requested, stats.frames_encoded), (256, 256));
    assert_eq!(samples(&fs::read(root.join("resumed.mp4")).unwrap()), 256);
    assert!(!root.join(".rve/cache").exists());
    drop(engine);
    let reopened = Engine::open(&root, AgentLimits::default()).unwrap();
    let restored = reopened
        .get_render_status(JobRequest {
            job_id: resumed.job_id,
        })
        .unwrap();
    assert_eq!(restored.state, JobState::Completed);
    assert!(restored.options.pipeline);
    drop(reopened);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn real_process_crash_resume_reuses_lossless_frames_and_reencodes_all_av1_samples() {
    let root = sandbox();
    let (_, previous) = crash(&root);
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    assert_eq!(
        engine
            .get_render_status(JobRequest {
                job_id: previous.job_id.clone()
            })
            .unwrap()
            .state,
        JobState::Interrupted
    );
    let mut resume = request("resumed.mp4");
    resume.resume_job_id = Some(previous.job_id.clone());
    let mut changed_settings = resume.clone();
    changed_settings.options.quantizer += 1;
    assert_eq!(
        engine.render_video(changed_settings).unwrap_err().code,
        ErrorCode::Conflict
    );
    let source = fs::read(root.join("scene.json")).unwrap();
    let mut changed: serde_json::Value = serde_json::from_slice(&source).unwrap();
    changed["name"] = json!("changed since interruption");
    fs::write(
        root.join("scene.json"),
        serde_json::to_vec(&changed).unwrap(),
    )
    .unwrap();
    assert_eq!(
        engine.render_video(resume.clone()).unwrap_err().code,
        ErrorCode::Conflict
    );
    fs::write(root.join("scene.json"), source).unwrap();
    let resumed = engine.render_video(resume.clone()).unwrap();
    assert_ne!(resumed.job_id, previous.job_id);
    assert_eq!(
        resumed.resume_from.as_deref(),
        Some(previous.job_id.as_str())
    );
    let done = wait(&engine, &resumed.job_id);
    assert_eq!(done.state, JobState::Completed, "{:?}", done.error);
    let stats = done.stats.unwrap();
    assert!(stats.cache_hits > 0);
    assert_eq!(stats.cache_hits + stats.cache_misses, 256);
    assert_eq!(stats.frames_requested, 256);
    assert_eq!(stats.frames_submitted, 256);
    assert_eq!(stats.frames_encoded, 256);
    assert_eq!(samples(&fs::read(root.join("resumed.mp4")).unwrap()), 256);
    let checkpoint_file = root.join(".rve/jobs").join(format!("{}.json", done.job_id));
    eprintln!(
        "resume evidence: {}",
        json!({"previous_job":previous.job_id,"new_job":done.job_id,
        "previous_checkpoint_frames":previous.checkpoint.as_ref().unwrap().frames_encoded,
        "frames_submitted":stats.frames_submitted,"frames_encoded":stats.frames_encoded,
        "cache_hits":stats.cache_hits,"cache_misses":stats.cache_misses,"engine_build_identity":engine_build_identity(),
        "checkpoint_file_blake3":blake3::hash(&fs::read(checkpoint_file).unwrap()).to_hex().to_string(),"encoded_segment_reuse":false})
    );
    let output_hash = blake3::hash(&fs::read(root.join("resumed.mp4")).unwrap());
    assert_eq!(
        engine.render_video(resume).unwrap_err().code,
        ErrorCode::Conflict
    );
    assert_eq!(
        blake3::hash(&fs::read(root.join("resumed.mp4")).unwrap()),
        output_hash
    );
    assert_eq!(engine.job_usage().unwrap().snapshot_bytes, 0);
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn protected_resume_is_explicit_and_preserves_verified_job_contract() {
    let root = sandbox();
    let (_, previous) = crash(&root);
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    let mut resume = request("resumed.mp4");
    // A fresh or uncached request cannot silently select a recovery-only policy.
    assert_eq!(
        engine
            .render_video_with_recovery_preservation(resume.clone())
            .unwrap_err()
            .code,
        ErrorCode::InvalidRequest
    );
    resume.resume_job_id = Some(previous.job_id.clone());
    let mut uncached = resume.clone();
    uncached.options.frame_cache = false;
    assert_eq!(
        engine
            .render_video_with_recovery_preservation(uncached)
            .unwrap_err()
            .code,
        ErrorCode::InvalidRequest
    );
    let mut changed = resume.clone();
    changed.options.quantizer += 1;
    assert_eq!(
        engine
            .render_video_with_recovery_preservation(changed)
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    let resumed = engine
        .render_video_with_recovery_preservation(resume)
        .unwrap();
    let done = wait(&engine, &resumed.job_id);
    assert_eq!(done.state, JobState::Completed, "{:?}", done.error);
    assert_eq!(done.resume_from.as_deref(), Some(previous.job_id.as_str()));
    let stats = done.stats.unwrap();
    assert_eq!((stats.frames_requested, stats.frames_encoded), (256, 256));
    assert!(stats.cache_hits > 0);
    assert_eq!(samples(&fs::read(root.join("resumed.mp4")).unwrap()), 256);
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn corrupt_checkpoint_is_an_error_and_verified_source_identity_is_checked_before_frames() {
    let root = sandbox();
    let (path, previous) = crash(&root);
    let mut envelope: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    envelope["status"]["content_hash"] = json!("corrupted");
    fs::write(&path, serde_json::to_vec_pretty(&envelope).unwrap()).unwrap();
    assert_eq!(
        Engine::open(&root, AgentLimits::default())
            .err()
            .unwrap()
            .code,
        ErrorCode::InvalidRequest
    );
    // A validly checksummed older adapter identity still cannot authorize reading this adapter's frames.
    let mut different = previous;
    different.checkpoint.as_mut().unwrap().source_identity = Some("0".repeat(64));
    envelope["status"] = serde_json::to_value(&different).unwrap();
    envelope["status_blake3"] = json!(
        blake3::hash(&serde_json::to_vec(&different).unwrap())
            .to_hex()
            .to_string()
    );
    fs::write(&path, serde_json::to_vec_pretty(&envelope).unwrap()).unwrap();
    let engine = Engine::open(&root, AgentLimits::default()).unwrap();
    let mut resume = request("resumed.mp4");
    resume.resume_job_id = Some(different.job_id);
    let job = engine.render_video(resume).unwrap();
    let done = wait(&engine, &job.job_id);
    assert_eq!(done.state, JobState::Failed);
    assert_eq!(done.error.unwrap().code, ErrorCode::Conflict);
    assert_eq!(done.progress.frames_requested, 0);
    assert!(!root.join("resumed.mp4").exists());
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}
