//! Exercise actual disk snapshots, independent cursors and audio-only cache invalidation.

use super::*;
use rve_audio::{AudioFormat, AudioLimits, AudioSource, PcmBlock, WavSink};
use std::io::Cursor;

fn setup() -> (PathBuf, PathBuf) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "project-audio-{}-{}",
            std::process::id(),
            TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
    fs::create_dir_all(&root).unwrap();
    let value = json!({"schema_version":3,"name":"audio snapshot","width":32,"height":32,
        "fps":{"numerator":10,"denominator":1},"duration_frames":10,"background":[0,0,0,1],"fonts":[],"layers":[],
        "audio":{"sample_rate":1000,"channels":1,"assets":[{"id":"voice","path":"voice.wav"}],
            "tracks":[{"id":"voice","asset":"voice","start_frame":0,"end_frame":10,"channel_map":[[1]]}],"word_cues":[]}});
    let path = root.join("scene.json");
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    write_audio(&root.join("voice.wav"), 0.25);
    (root, path)
}

fn write_audio(path: &Path, sample: f32) {
    let limits = AudioLimits::default();
    let format = AudioFormat {
        sample_rate: 1000,
        channels: 1,
    };
    let mut bytes = Cursor::new(Vec::new());
    let mut sink = WavSink::new(&mut bytes, format, &limits).unwrap();
    sink.write_block(&PcmBlock::new(0, format, vec![sample; 1000], &limits).unwrap())
        .unwrap();
    sink.finalize().unwrap();
    fs::write(path, bytes.into_inner()).unwrap();
}

#[test]
fn copied_audio_is_the_verified_snapshot_and_obeys_budget_and_cancellation() {
    let (root, path) = setup();
    let original = fs::read(root.join("voice.wav")).unwrap();
    let project = Project::open(&path).unwrap();
    fs::remove_file(root.join("voice.wav")).unwrap();
    let mut output = Vec::new();
    let copied = project
        .audio_inputs
        .copy_snapshot_cancellable("voice", &mut output, original.len() as u64, || false)
        .unwrap();
    assert_eq!(copied, original.len() as u64);
    assert_eq!(output, original);
    // Budget and missing-ID failures do not emit any bytes.
    let mut rejected = Vec::new();
    assert!(
        project
            .audio_inputs
            .copy_snapshot_cancellable("voice", &mut rejected, original.len() as u64 - 1, || false,)
            .is_err()
    );
    assert!(
        project
            .audio_inputs
            .copy_snapshot_cancellable("missing", &mut rejected, u64::MAX, || false,)
            .is_err()
    );
    assert!(matches!(
        project
            .audio_inputs
            .copy_snapshot_cancellable("voice", &mut rejected, u64::MAX, || true,),
        Err(ProjectError::Cancelled)
    ));
    assert!(rejected.is_empty());
    // Cancellation after a write leaves staged bytes for the caller to discard.
    let checks = std::cell::Cell::new(0);
    assert!(matches!(
        project
            .audio_inputs
            .copy_snapshot_cancellable("voice", &mut rejected, u64::MAX, || {
                checks.set(checks.get() + 1);
                checks.get() == 4
            }),
        Err(ProjectError::Cancelled)
    ));
    assert!(!rejected.is_empty());
    drop(project);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn copied_audio_rejects_corrupted_private_snapshot() {
    let (root, path) = setup();
    let project = Project::open(&path).unwrap();
    let stage = fs::read_dir(root.join(".rve/audio-inputs"))
        .unwrap()
        .map(Result::unwrap)
        .find(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".rve-audio-")
        })
        .unwrap()
        .path();
    // Alter one byte without changing the length to exercise digest validation.
    use std::io::{Seek, SeekFrom, Write};
    let mut captured = fs::OpenOptions::new()
        .write(true)
        .open(stage.join("payload.wav"))
        .unwrap();
    captured.seek(SeekFrom::Start(100)).unwrap();
    captured.write_all(&[0x99]).unwrap();
    drop(captured);
    let mut output = Vec::new();
    assert!(
        project
            .audio_inputs
            .copy_snapshot_cancellable("voice", &mut output, u64::MAX, || false,)
            .is_err()
    );
    // A caller must discard output on error; invalid bytes can already have been written.
    assert!(!output.is_empty());
    drop(project);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn copied_audio_handles_multiple_blocks_short_writes_and_writer_failure() {
    use std::io::{self, Write};

    struct PartialWriter {
        bytes: Vec<u8>,
        fail_after: Option<usize>,
    }
    impl Write for PartialWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self
                .fail_after
                .is_some_and(|limit| self.bytes.len() >= limit)
            {
                return Err(io::Error::other("injected write failure"));
            }
            // Exercise write_all with repeated short successful writes.
            let remaining = self
                .fail_after
                .map_or(usize::MAX, |limit| limit - self.bytes.len());
            let count = bytes.len().min(257).min(remaining);
            self.bytes.extend_from_slice(&bytes[..count]);
            Ok(count)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let (root, path) = setup();
    let limits = AudioLimits::default();
    let format = AudioFormat {
        sample_rate: 1000,
        channels: 1,
    };
    let mut bytes = Cursor::new(Vec::new());
    let mut sink = WavSink::new(&mut bytes, format, &limits).unwrap();
    // Generate a large source using the audio API's normal bounded block size.
    for block in 0..70 {
        sink.write_block(&PcmBlock::new(block * 1000, format, vec![0.25; 1000], &limits).unwrap())
            .unwrap();
    }
    sink.finalize().unwrap();
    let original = bytes.into_inner();
    assert!(original.len() > 65_536);
    fs::write(root.join("voice.wav"), &original).unwrap();
    let project = Project::open(&path).unwrap();
    let mut short = PartialWriter {
        bytes: Vec::new(),
        fail_after: None,
    };
    assert_eq!(
        project
            .audio_inputs
            .copy_snapshot_cancellable("voice", &mut short, original.len() as u64, || false)
            .unwrap(),
        original.len() as u64
    );
    assert_eq!(short.bytes, original);
    let mut failing = PartialWriter {
        bytes: Vec::new(),
        fail_after: Some(1024),
    };
    assert!(
        project
            .audio_inputs
            .copy_snapshot_cancellable("voice", &mut failing, u64::MAX, || false)
            .is_err()
    );
    assert_eq!(failing.bytes.len(), 1024);
    drop(project);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn rf64_opt_in_preserves_snapshot_and_explicit_byte_limit() {
    let (root, path) = setup();
    let samples = 1000u64;
    let data_bytes = samples * 2;
    let mut wav = Vec::new();
    // RF64 PCM16 with a real ds64 sample count and a short deterministic payload.
    wav.extend_from_slice(b"RF64");
    wav.extend_from_slice(&u32::MAX.to_le_bytes());
    wav.extend_from_slice(b"WAVEds64");
    wav.extend_from_slice(&28u32.to_le_bytes());
    wav.extend_from_slice(&(data_bytes + 72).to_le_bytes());
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    wav.extend_from_slice(&samples.to_le_bytes());
    wav.extend_from_slice(&0u32.to_le_bytes());
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1000u32.to_le_bytes());
    wav.extend_from_slice(&2000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&u32::MAX.to_le_bytes());
    for _ in 0..samples {
        wav.extend_from_slice(&16384i16.to_le_bytes());
    }
    fs::write(root.join("voice.wav"), &wav).unwrap();
    assert!(Project::open(&path).is_err());
    // Both budgets start one byte below the input size.
    let mut limits = ResourceLimits {
        max_audio_asset_bytes: wav.len() as u64 - 1,
        max_total_audio_asset_bytes: wav.len() as u64 - 1,
        ..ResourceLimits::default()
    };
    assert!(Project::open_with_rf64_input(&path, &limits).is_err());
    limits.max_audio_asset_bytes += 1;
    // The aggregate store budget also accounts for the private ownership marker.
    limits.max_total_audio_asset_bytes = wav.len() as u64 + 256;
    let store = root.join(".rve/audio-inputs");
    // Cancel only after the private payload has received bytes, exercising stage cleanup.
    let cancelled = Project::open_with_rf64_input_cancellable(&path, &limits, || {
        fs::read_dir(&store).ok().is_some_and(|entries| {
            entries.flatten().any(|entry| {
                entry
                    .path()
                    .join("payload.wav")
                    .metadata()
                    .is_ok_and(|metadata| metadata.len() > 0)
            })
        })
    });
    assert!(matches!(cancelled, Err(ProjectError::Cancelled)));
    assert!(!fs::read_dir(&store).unwrap().flatten().any(|entry| {
        entry
            .file_name()
            .to_string_lossy()
            .starts_with(".rve-audio-")
    }));
    let project = Project::open_with_rf64_input(&path, &limits).unwrap();
    fs::write(root.join("voice.wav"), b"changed").unwrap();
    let mut timeline = project
        .audio_inputs
        .timeline_source(&project.scene)
        .unwrap();
    assert_eq!(
        timeline.read_block(16).unwrap().unwrap().samples,
        vec![0.5; 16]
    );
    drop((timeline, project));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn validate_inputs_accepts_relative_audio_project_root() {
    let (root, path) = setup();
    let scene: Scene = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    // Preserve the relative ../ components so the staging root normalization is exercised.
    let cwd = std::env::current_dir().unwrap();
    let relative = root.strip_prefix(&cwd).unwrap();
    assert!(!relative.is_absolute());
    validate_inputs(&scene, relative).unwrap();
    validate_inputs(&scene, &root).unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[cfg(feature = "audio-decode")]
#[test]
fn compressed_flac_scene_snapshot_trim_and_loop_match_wav() {
    let (root, path) = setup();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../audio/tests/fixtures/compressed");
    fs::copy(fixtures.join("tone.flac"), root.join("voice.flac")).unwrap();
    fs::copy(fixtures.join("source.wav"), root.join("reference.wav")).unwrap();
    let mut value: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    value["audio"]["sample_rate"] = 48000.into();
    value["audio"]["channels"] = 2.into();
    value["audio"]["assets"][0]["path"] = "voice.flac".into();
    value["audio"]["tracks"][0]["channel_map"] = json!([[1, 0], [0, 1]]);
    value["audio"]["tracks"][0]["source_start_sample"] = 100.into();
    value["audio"]["tracks"][0]["source_end_sample"] = 500.into();
    value["audio"]["tracks"][0]["loop"] = true.into();
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    let compressed = Project::open(&path).unwrap();
    value["audio"]["assets"][0]["path"] = "reference.wav".into();
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    let reference = Project::open(&path).unwrap();
    // Changing the original after admission must not change the captured compressed input.
    fs::write(root.join("voice.flac"), b"changed").unwrap();
    let mut a = compressed
        .audio_inputs
        .timeline_source(&compressed.scene)
        .unwrap();
    let mut b = reference
        .audio_inputs
        .timeline_source(&reference.scene)
        .unwrap();
    loop {
        match (a.read_block(333).unwrap(), b.read_block(333).unwrap()) {
            (Some(left), Some(right)) => {
                assert_eq!(left.start_sample, right.start_sample);
                assert_eq!(left.samples, right.samples);
            }
            (None, None) => break,
            _ => panic!("timeline lengths differ"),
        }
    }
    drop((a, b, compressed, reference));
    fs::remove_dir_all(root).unwrap();
}

#[cfg(feature = "audio-decode")]
#[test]
fn truncated_tagged_mp3_is_rejected_before_scene_admission_and_stage_is_removed() {
    let (root, path) = setup();
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../audio/tests/fixtures/compressed/tone.mp3");
    let mut bytes = fs::read(fixture).unwrap();
    bytes.truncate(bytes.len() - 1000);
    fs::write(root.join("voice.mp3"), bytes).unwrap();
    let mut value: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    value["audio"]["sample_rate"] = 48_000.into();
    value["audio"]["channels"] = 2.into();
    value["audio"]["assets"][0]["path"] = "voice.mp3".into();
    value["audio"]["tracks"][0]["channel_map"] = json!([[1, 0], [0, 1]]);
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    // Failed compressed validation must not leave an owned staging payload behind.
    assert!(Project::open(&path).is_err());
    assert_eq!(partial_count(&root), 0);
    fs::remove_dir_all(root).unwrap();
}

fn write_audio_halves(path: &Path, first: f32, second: f32) {
    let limits = AudioLimits::default();
    let format = AudioFormat {
        sample_rate: 1000,
        channels: 1,
    };
    let mut bytes = Cursor::new(Vec::new());
    let mut sink = WavSink::new(&mut bytes, format, &limits).unwrap();
    let samples = (0..1000)
        .map(|index| if index < 500 { first } else { second })
        .collect();
    sink.write_block(&PcmBlock::new(0, format, samples, &limits).unwrap())
        .unwrap();
    sink.finalize().unwrap();
    fs::write(path, bytes.into_inner()).unwrap();
}

fn partial_count(root: &Path) -> usize {
    fs::read_dir(root.join(".rve/audio-inputs"))
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".partial"))
        .count()
}

#[test]
fn project_open_cancels_during_audio_copy_and_removes_its_stage() {
    use std::cell::Cell;
    let (root, path) = setup();
    let observed = Cell::new(false);
    let result = Project::open_with_limits_and_kernels_cancellable(
        &path,
        &ResourceLimits::default(),
        rve_render::kernels::TrustedKernelRegistry::builtin(),
        || {
            let directory = root.join(".rve/audio-inputs");
            let has_written_stage = fs::read_dir(directory)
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
            observed.set(observed.get() || has_written_stage);
            has_written_stage
        },
    );
    assert!(matches!(result, Err(ProjectError::Cancelled)));
    assert!(observed.get());
    assert_eq!(partial_count(&root), 0);
    assert!(root.join("voice.wav").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn audio_snapshot_cancels_during_validation_and_while_waiting_for_lock() {
    use std::cell::Cell;
    let (root, path) = setup();
    let scene: Scene = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let canonical = root.canonicalize().unwrap();
    let full_length = fs::metadata(root.join("voice.wav")).unwrap().len();
    let sightings = Cell::new(0usize);
    let result =
        AudioInputs::load_cancellable(&scene, &canonical, &ResourceLimits::default(), || {
            let complete = fs::read_dir(root.join(".rve/audio-inputs"))
                .ok()
                .into_iter()
                .flatten()
                .filter_map(Result::ok)
                .any(|entry| {
                    entry
                        .path()
                        .join("payload.wav")
                        .metadata()
                        .is_ok_and(|metadata| metadata.len() == full_length)
                });
            if complete {
                sightings.set(sightings.get() + 1);
            }
            sightings.get() >= 3
        });
    assert!(matches!(result, Err(ProjectError::Cancelled)));
    assert!(sightings.get() >= 3);
    assert_eq!(partial_count(&root), 0);
    let lock_path = root.join(".rve/audio-inputs/owner.lock");
    let owner = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(lock_path)
        .unwrap();
    owner.lock().unwrap();
    let mut checks = 0;
    let start = std::time::Instant::now();
    let result =
        AudioInputs::load_cancellable(&scene, &canonical, &ResourceLimits::default(), || {
            checks += 1;
            checks >= 4
        });
    assert!(matches!(result, Err(ProjectError::Cancelled)));
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
    assert_eq!(partial_count(&root), 0);
    drop(owner);
    fs::remove_dir_all(root).unwrap();
}

fn envelope_stages(root: &Path) -> usize {
    let directory = root.join(".rve/audio-envelopes");
    if !directory.exists() {
        return 0;
    }
    fs::read_dir(directory)
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".rve-envelope-")
        })
        .count()
}

#[test]
fn envelope_snapshot_pins_captured_audio_and_cleans_up_after_last_reader() {
    use rve_audio::envelope::EnvelopeMeasure;
    let (root, path) = setup();
    let first = Project::open(&path).unwrap();
    let envelope = first
        .audio_inputs
        .capture_envelope(
            &first.scene,
            &root,
            100,
            EnvelopeMeasure::Peak,
            EnvelopeLimits::default(),
        )
        .unwrap();
    assert_eq!(envelope.disk_bytes(), 80);
    let same = first
        .audio_inputs
        .capture_envelope(
            &first.scene,
            &root,
            100,
            EnvelopeMeasure::Peak,
            EnvelopeLimits::default(),
        )
        .unwrap();
    // Identity depends on captured content and settings, never on the private stage name.
    assert_eq!(envelope.identity(), same.identity());
    drop(same);
    assert!(
        (envelope
            .sample_frame(first.scene.fps, rve_scene::FrameSample::integer(3))
            .unwrap()
            - 0.25)
            .abs()
            < 0.0001
    );
    let held = envelope.clone();
    write_audio(&root.join("voice.wav"), -0.75);
    let second = Project::open(&path).unwrap();
    let changed = second
        .audio_inputs
        .capture_envelope(
            &second.scene,
            &root,
            100,
            EnvelopeMeasure::Peak,
            EnvelopeLimits::default(),
        )
        .unwrap();
    assert_ne!(envelope.identity(), changed.identity());
    assert!(
        (changed
            .sample_frame(second.scene.fps, rve_scene::FrameSample::integer(3))
            .unwrap()
            - 0.75)
            .abs()
            < 0.0001
    );
    assert_eq!(envelope_stages(&root), 2);
    drop(first);
    drop(envelope);
    // The last reader owns the private stage even after the original project is dropped.
    assert!(
        (held
            .sample_frame(second.scene.fps, rve_scene::FrameSample::integer(3))
            .unwrap()
            - 0.25)
            .abs()
            < 0.0001
    );
    drop(held);
    assert_eq!(envelope_stages(&root), 1);
    drop(changed);
    drop(second);
    assert_eq!(envelope_stages(&root), 0);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn envelope_snapshot_rejects_budgets_and_preserves_unknown_store_files() {
    use rve_audio::envelope::EnvelopeMeasure;
    let (root, path) = setup();
    let project = Project::open(&path).unwrap();
    for limits in [
        EnvelopeLimits {
            max_payload_bytes: 79,
            ..EnvelopeLimits::default()
        },
        EnvelopeLimits {
            max_analysis_frames: 999,
            ..EnvelopeLimits::default()
        },
        EnvelopeLimits {
            max_store_bytes: 100,
            ..EnvelopeLimits::default()
        },
        EnvelopeLimits {
            max_payload_bytes: u64::MAX,
            ..EnvelopeLimits::default()
        },
    ] {
        assert!(
            project
                .audio_inputs
                .capture_envelope(&project.scene, &root, 100, EnvelopeMeasure::Peak, limits)
                .is_err()
        );
        assert_eq!(envelope_stages(&root), 0);
    }
    let directory = root.join(".rve/audio-envelopes");
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("user-data"), b"keep").unwrap();
    assert!(
        project
            .audio_inputs
            .capture_envelope(
                &project.scene,
                &root,
                100,
                EnvelopeMeasure::Peak,
                EnvelopeLimits::default()
            )
            .is_err()
    );
    assert_eq!(fs::read(directory.join("user-data")).unwrap(), b"keep");
    drop(project);
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn envelope_store_rejects_symlink_before_writing_to_target() {
    use rve_audio::envelope::EnvelopeMeasure;
    let (root, path) = setup();
    let project = Project::open(&path).unwrap();
    let target = root.join("unrelated");
    fs::create_dir(&target).unwrap();
    std::os::unix::fs::symlink(&target, root.join(".rve/audio-envelopes")).unwrap();
    assert!(
        project
            .audio_inputs
            .capture_envelope(
                &project.scene,
                &root,
                100,
                EnvelopeMeasure::Peak,
                EnvelopeLimits::default(),
            )
            .is_err()
    );
    // No stage, lock or payload may be created behind a redirected store directory.
    assert_eq!(fs::read_dir(target).unwrap().count(), 0);
    drop(project);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn real_audio_driver_changes_placement_and_only_affected_cache_keys() {
    use rve_render::{Backend, Renderer};
    let (root, path) = setup();
    let mut document: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    document["schema_version"] = json!(16);
    document["background"] = json!([0, 0, 0, 0]);
    document["layers"] = json!([{"id":"driven","content":{"type":"rect","width":2.0,"height":2.0},
        "color":[0,1,0,1],"audio_driver":{"property":"x","measure":"peak","window_samples":100,
        "gain":8.0,"bias":0.0,"min":0.0,"max":8.0}}]);
    fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
    let first = Project::open(&path).unwrap();
    // Opening pins audio sources without starting a potentially long envelope analysis.
    assert_eq!(envelope_stages(&root), 0);
    assert!(matches!(
        first.prepare_audio_envelope(|| true),
        Err(ProjectError::Cancelled)
    ));
    assert_eq!(envelope_stages(&root), 0);
    first.prepare_audio_envelope(|| false).unwrap();
    assert_eq!(envelope_stages(&root), 1);
    let cache = FrameCache::new(&root, 1024 * 1024).unwrap();
    let first_key = cache.key(&first, 0).unwrap();
    assert_eq!(first_key, cache.key(&first, 5).unwrap());
    let mut renderer =
        Renderer::new_with_inputs(&first.scene, first.render_inputs.clone(), Backend::Cpu).unwrap();
    let frame = renderer.render(&first.scene, 0).unwrap();
    let pixel = |frame: &rve_render::Frame, x: usize| -> [u8; 4] {
        frame.rgba[x * 4..x * 4 + 4].try_into().unwrap()
    };
    assert_eq!(pixel(&frame, 2), [0, 255, 0, 255]);
    assert_eq!(pixel(&frame, 6), [0, 0, 0, 0]);
    // A different original WAV cannot alter an already captured project or its prepared output.
    write_audio_halves(&root.join("voice.wav"), 0.25, 0.75);
    assert_eq!(first_key, cache.key(&first, 0).unwrap());
    let changed = Project::open(&path).unwrap();
    assert_eq!(first_key, cache.key(&changed, 0).unwrap());
    assert_ne!(first_key, cache.key(&changed, 5).unwrap());
    let mut changed_renderer =
        Renderer::new_with_inputs(&changed.scene, changed.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let changed_frame = changed_renderer.render(&changed.scene, 5).unwrap();
    assert_eq!(pixel(&changed_frame, 6), [0, 255, 0, 255]);
    assert_eq!(pixel(&changed_frame, 2), [0, 0, 0, 0]);
    drop(renderer);
    drop(changed_renderer);
    drop(first);
    drop(changed);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn concurrent_preparation_reuses_one_project_owned_envelope() {
    let (root, path) = setup();
    let mut document: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    document["schema_version"] = json!(16);
    document["layers"] = json!([{"id":"driver","content":{"type":"circle","radius":2},"color":[1,1,1,1],
        "audio_driver":{"property":"x","measure":"peak","window_samples":100,"gain":1.0,"bias":0.0,"min":0.0,"max":1.0}}]);
    fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
    let project = Project::open(&path).unwrap();
    assert_eq!(envelope_stages(&root), 0);
    std::thread::scope(|scope| {
        let first = scope.spawn(|| project.prepare_audio_envelope(|| false));
        let second = scope.spawn(|| project.prepare_audio_envelope(|| false));
        first.join().unwrap().unwrap();
        second.join().unwrap().unwrap();
    });
    // Concurrent callers share one completed file instead of separately decoding the timeline.
    assert_eq!(envelope_stages(&root), 1);
    drop(project);
    assert_eq!(envelope_stages(&root), 0);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn envelope_cache_reuses_verifies_and_evicts_across_project_opens() {
    use std::{
        io::{Seek, SeekFrom, Write},
        sync::Arc,
    };
    let (root, path) = setup();
    let mut document: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    document["schema_version"] = json!(16);
    document["layers"] = json!([{"id":"driver","content":{"type":"circle","radius":2},"color":[1,1,1,1],
        "audio_driver":{"property":"x","measure":"peak","window_samples":100,"gain":1.0,"bias":0.0,"min":0.0,"max":1.0}}]);
    fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
    let cache = Arc::new(EnvelopeCache::new(1024, 1).unwrap());
    let open = || {
        Project::open_with_envelope_cache_cancellable(
            &path,
            &ResourceLimits::default(),
            rve_render::kernels::TrustedKernelRegistry::builtin(),
            Some(cache.clone()),
            || false,
        )
        .unwrap()
    };
    let first = open();
    first.prepare_audio_envelope(|| false).unwrap();
    assert_eq!(cache.stats().unwrap().builds, 1);
    drop(first);
    assert_eq!(envelope_stages(&root), 1);
    let second = open();
    second.prepare_audio_envelope(|| false).unwrap();
    assert_eq!(cache.stats().unwrap().hits, 1);
    assert_eq!(cache.stats().unwrap().builds, 1);
    drop(second);
    // Corrupt the private payload to prove a later project checks it before reuse.
    let stage = fs::read_dir(root.join(".rve/audio-envelopes"))
        .unwrap()
        .map(Result::unwrap)
        .find(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".rve-envelope-")
        })
        .unwrap()
        .path();
    let mut payload = fs::OpenOptions::new()
        .write(true)
        .open(stage.join("payload.env"))
        .unwrap();
    payload.seek(SeekFrom::Start(40)).unwrap();
    payload.write_all(&0.9f32.to_le_bytes()).unwrap();
    drop(payload);
    let repaired = open();
    repaired.prepare_audio_envelope(|| false).unwrap();
    assert_eq!(cache.stats().unwrap().corrupt_entries, 1);
    assert_eq!(cache.stats().unwrap().builds, 2);
    let amplitude = repaired
        .render_inputs
        .audio_envelope
        .as_ref()
        .unwrap()
        .sample_frame(repaired.scene.fps, rve_scene::FrameSample::integer(0))
        .unwrap();
    assert!((amplitude - 0.25).abs() < 0.0001);
    drop(repaired);
    // Analysis settings are part of the identity even when a constant signal gives the same result.
    document["layers"][0]["audio_driver"]["measure"] = json!("rms");
    fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
    let different_measure = open();
    different_measure.prepare_audio_envelope(|| false).unwrap();
    assert_eq!(cache.stats().unwrap().builds, 3);
    drop(different_measure);
    document["layers"][0]["audio_driver"]["measure"] = json!("peak");
    fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
    write_audio(&root.join("voice.wav"), 0.75);
    let changed = open();
    changed.prepare_audio_envelope(|| false).unwrap();
    assert_eq!(cache.stats().unwrap().builds, 4);
    assert_eq!(cache.stats().unwrap().entries, 1);
    assert_eq!(envelope_stages(&root), 1);
    drop(changed);
    drop(cache);
    assert_eq!(envelope_stages(&root), 0);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn envelope_cache_coalesces_concurrent_project_builds() {
    use std::sync::{Arc, Barrier};
    let (root, path) = setup();
    let mut document: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    document["schema_version"] = json!(16);
    document["layers"] = json!([{"id":"driver","content":{"type":"circle","radius":2},"color":[1,1,1,1],
        "audio_driver":{"property":"x","measure":"peak","window_samples":100,"gain":1.0,"bias":0.0,"min":0.0,"max":1.0}}]);
    fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
    let cache = Arc::new(EnvelopeCache::new(1024, 2).unwrap());
    let open = || {
        Project::open_with_envelope_cache_cancellable(
            &path,
            &ResourceLimits::default(),
            rve_render::kernels::TrustedKernelRegistry::builtin(),
            Some(cache.clone()),
            || false,
        )
        .unwrap()
    };
    let first = open();
    let second = open();
    let barrier = Barrier::new(2);
    std::thread::scope(|scope| {
        let a = scope.spawn(|| {
            barrier.wait();
            first.prepare_audio_envelope(|| false)
        });
        let b = scope.spawn(|| {
            barrier.wait();
            second.prepare_audio_envelope(|| false)
        });
        a.join().unwrap().unwrap();
        b.join().unwrap().unwrap();
    });
    // Separate project captures share the same bounded, checksum-verified completed stage.
    assert_eq!(cache.stats().unwrap().builds, 1);
    assert_eq!(cache.stats().unwrap().hits, 1);
    assert_eq!(envelope_stages(&root), 1);
    drop(first);
    drop(second);
    drop(cache);
    assert_eq!(envelope_stages(&root), 0);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn envelope_larger_than_cache_budget_is_renderable_but_not_retained() {
    use std::sync::Arc;
    let (root, path) = setup();
    let mut document: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    document["schema_version"] = json!(16);
    document["layers"] = json!([{"id":"driver","content":{"type":"circle","radius":2},"color":[1,1,1,1],
        "audio_driver":{"property":"x","measure":"peak","window_samples":100,"gain":1.0,"bias":0.0,"min":0.0,"max":1.0}}]);
    fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
    let cache = Arc::new(EnvelopeCache::new(79, 1).unwrap());
    for _ in 0..2 {
        let project = Project::open_with_envelope_cache_cancellable(
            &path,
            &ResourceLimits::default(),
            rve_render::kernels::TrustedKernelRegistry::builtin(),
            Some(cache.clone()),
            || false,
        )
        .unwrap();
        project.prepare_audio_envelope(|| false).unwrap();
        assert_eq!(cache.stats().unwrap().entries, 0);
        drop(project);
        assert_eq!(envelope_stages(&root), 0);
    }
    assert_eq!(cache.stats().unwrap().builds, 2);
    drop(cache);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn failed_envelope_analysis_removes_only_its_private_stage() {
    use rve_audio::envelope::EnvelopeMeasure;
    let (root, path) = setup();
    // Construct a valid float WAV, then simulate corruption of its private captured snapshot.
    let samples = 1000u32;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + samples * 4).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&3u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1000u32.to_le_bytes());
    wav.extend_from_slice(&4000u32.to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes());
    wav.extend_from_slice(&32u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(samples * 4).to_le_bytes());
    for _ in 0..samples {
        wav.extend_from_slice(&0.25f32.to_le_bytes());
    }
    fs::write(root.join("voice.wav"), wav).unwrap();
    let project = Project::open(&path).unwrap();
    let stage = fs::read_dir(root.join(".rve/audio-inputs"))
        .unwrap()
        .map(Result::unwrap)
        .find(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".rve-audio-")
        })
        .unwrap()
        .path();
    use std::io::{Seek, SeekFrom, Write};
    let mut captured = fs::OpenOptions::new()
        .write(true)
        .open(stage.join("payload.wav"))
        .unwrap();
    captured.seek(SeekFrom::Start(44 + 100 * 4)).unwrap();
    captured.write_all(&f32::NAN.to_le_bytes()).unwrap();
    drop(captured);
    assert!(
        project
            .audio_inputs
            .capture_envelope(
                &project.scene,
                &root,
                100,
                EnvelopeMeasure::Peak,
                EnvelopeLimits::default()
            )
            .is_err()
    );
    assert_eq!(envelope_stages(&root), 0);
    // A finite but altered sample can be analyzed, yet its snapshot digest must reject publication.
    let mut captured = fs::OpenOptions::new()
        .write(true)
        .open(stage.join("payload.wav"))
        .unwrap();
    captured.seek(SeekFrom::Start(44 + 100 * 4)).unwrap();
    captured.write_all(&0.5f32.to_le_bytes()).unwrap();
    drop(captured);
    let result = project.audio_inputs.capture_envelope(
        &project.scene,
        &root,
        100,
        EnvelopeMeasure::Peak,
        EnvelopeLimits::default(),
    );
    assert!(
        matches!(result, Err(ProjectError::Invalid(message)) if message.contains("snapshot changed"))
    );
    assert_eq!(envelope_stages(&root), 0);
    assert!(root.join("voice.wav").exists());
    drop(project);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn concurrent_envelope_captures_share_the_store_budget() {
    use rve_audio::envelope::EnvelopeMeasure;
    use std::sync::{Arc, Barrier};
    let (root, path) = setup();
    let project = Project::open(&path).unwrap();
    let barrier = Arc::new(Barrier::new(2));
    let limits = EnvelopeLimits {
        max_store_bytes: 4200,
        ..EnvelopeLimits::default()
    };
    let (first, second) = std::thread::scope(|scope| {
        let first_barrier = barrier.clone();
        let project_ref = &project;
        let root_ref = &root;
        let first = scope.spawn(move || {
            first_barrier.wait();
            project_ref.audio_inputs.capture_envelope(
                &project_ref.scene,
                root_ref,
                100,
                EnvelopeMeasure::Peak,
                limits,
            )
        });
        let second = scope.spawn(|| {
            barrier.wait();
            project.audio_inputs.capture_envelope(
                &project.scene,
                &root,
                100,
                EnvelopeMeasure::Peak,
                limits,
            )
        });
        (first.join().unwrap(), second.join().unwrap())
    });
    // One live stage consumes enough disk reservation that the other must fail safely.
    assert_ne!(first.is_ok(), second.is_ok());
    assert_eq!(envelope_stages(&root), 1);
    drop(first);
    drop(second);
    drop(project);
    assert_eq!(envelope_stages(&root), 0);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn envelope_cancellation_cleans_partial_stage_and_returns_typed_error() {
    use rve_audio::envelope::EnvelopeMeasure;
    let (root, path) = setup();
    let project = Project::open(&path).unwrap();
    let mut checks = 0;
    let result = project.audio_inputs.capture_envelope_cancellable(
        &project.scene,
        &root,
        100,
        EnvelopeMeasure::Peak,
        EnvelopeLimits::default(),
        || {
            checks += 1;
            checks >= 5
        },
    );
    assert!(matches!(result, Err(ProjectError::Cancelled)));
    assert_eq!(envelope_stages(&root), 0);
    assert!(root.join("voice.wav").exists());
    drop(project);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn envelope_cancellation_interrupts_wait_for_busy_store() {
    use rve_audio::envelope::EnvelopeMeasure;
    let (root, path) = setup();
    let project = Project::open(&path).unwrap();
    let directory = root.join(".rve/audio-envelopes");
    fs::create_dir_all(&directory).unwrap();
    let owner = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("owner.lock"))
        .unwrap();
    owner.lock().unwrap();
    let mut checks = 0;
    let start = std::time::Instant::now();
    let result = project.audio_inputs.capture_envelope_cancellable(
        &project.scene,
        &root,
        100,
        EnvelopeMeasure::Peak,
        EnvelopeLimits::default(),
        || {
            checks += 1;
            checks >= 4
        },
    );
    assert!(matches!(result, Err(ProjectError::Cancelled)));
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
    assert_eq!(envelope_stages(&root), 0);
    drop(owner);
    drop(project);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn immutable_audio_matches_identity_and_does_not_invalidate_visual_cache() {
    let (root, path) = setup();
    let first = Project::open(&path).unwrap();
    assert_eq!(first.audio_inputs.disk_bytes(), 2044);
    assert!(first.audio_inputs.resident_bytes() < 32 * 1024);
    let cache = FrameCache::new(&root, 1024 * 1024).unwrap();
    let key = cache.key(&first, 0).unwrap();
    write_audio(&root.join("voice.wav"), -0.75);
    let second = Project::open(&path).unwrap();
    assert_ne!(first.content_hash, second.content_hash);
    assert_ne!(first.audio_asset_hashes, second.audio_asset_hashes);
    assert_eq!(key, cache.key(&second, 0).unwrap());
    let mut source = first.audio_inputs.timeline_source(&first.scene).unwrap();
    let block = source.read_block(37).unwrap().unwrap();
    assert!(
        block
            .samples
            .iter()
            .all(|sample| (*sample - 0.25).abs() < 0.0001)
    );
    assert!(first.check_output(&root.join("voice.wav")).is_err());
    assert!(
        first
            .check_output(&root.join(".rve/audio-inputs/owner.lock"))
            .is_err()
    );
    assert_eq!(partial_count(&root), 2);
    drop(first);
    // The live runtime reader retains its own snapshot after the Project has been dropped.
    assert_eq!(partial_count(&root), 2);
    assert_eq!(source.read_block(37).unwrap().unwrap().start_sample, 37);
    drop(source);
    assert_eq!(partial_count(&root), 1);
    drop(second);
    assert_eq!(partial_count(&root), 0);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn trims_matrices_truncation_and_disk_budgets_fail_before_admission() {
    let (root, path) = setup();
    let original: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for field in ["trim", "matrix"] {
        let mut value = original.clone();
        if field == "trim" {
            value["audio"]["tracks"][0]["source_end_sample"] = 1001.into();
        } else {
            value["audio"]["tracks"][0]["channel_map"] = json!([[1, 0]]);
        }
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(Project::open(&path).is_err(), "{field}");
        assert_eq!(partial_count(&root), 0);
    }
    let scene: Scene = serde_json::from_value(original.clone()).unwrap();
    let limits = ResourceLimits {
        max_total_audio_asset_bytes: 100,
        ..ResourceLimits::default()
    };
    assert!(AudioInputs::load(&scene, &root, &limits).is_err());
    assert_eq!(partial_count(&root), 0);
    let mut bytes = fs::read(root.join("voice.wav")).unwrap();
    bytes.pop();
    fs::write(root.join("voice.wav"), bytes).unwrap();
    fs::write(&path, serde_json::to_vec(&original).unwrap()).unwrap();
    assert!(Project::open(&path).is_err());
    assert_eq!(partial_count(&root), 0);
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn audio_store_symlink_is_rejected_before_writing_outside_project() {
    let (root, path) = setup();
    let outside = root.with_extension("outside");
    fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, root.join(".rve")).unwrap();
    assert!(Project::open(&path).is_err());
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir(outside).unwrap();
}
