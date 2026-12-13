use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

struct TestRoot(PathBuf);

impl TestRoot {
    fn new() -> Self {
        // Keep project data, child temporary files, and caches on the KIOXIA-backed workspace.
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "cli-edit-media-{}-{}",
                std::process::id(),
                NEXT_ROOT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(root.join("tmp")).unwrap();
        fs::create_dir_all(root.join("cache")).unwrap();
        Self(root)
    }

    fn path(&self, child: &str) -> PathBuf {
        self.0.join(child)
    }
}

impl Drop for TestRoot {
    fn drop(&mut self) {
        // Remove only this test's uniquely named fixture directory.
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(root: &TestRoot, args: &[&str]) -> Output {
    // Keep all subprocess scratch data within this fixture on the project SSD.
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .env("TMPDIR", root.path("tmp"))
        .env("XDG_CACHE_HOME", root.path("cache"))
        .output()
        .unwrap()
}

fn success(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn make_project(root: &TestRoot) -> (PathBuf, Value, Vec<u8>) {
    let project_dir = root.path("project");
    success(run(
        root,
        &[
            "project",
            "new",
            project_dir.to_str().unwrap(),
            "--style",
            "flat-vector",
        ],
    ));
    let source = project_dir.join("scene.json");
    let bytes = fs::read(&source).unwrap();
    let scene: Value = serde_json::from_slice(&bytes).unwrap();
    (source, scene, bytes)
}

fn write_pcm16_mono_wav(path: &PathBuf, sample_frames: u32) {
    // Write a minimal standards-compliant little-endian RIFF/WAVE PCM file using std only.
    let data_bytes = sample_frames * 2;
    let mut bytes = Vec::with_capacity(44 + data_bytes as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16_u32.to_le_bytes());
    bytes.extend_from_slice(&1_u16.to_le_bytes());
    bytes.extend_from_slice(&1_u16.to_le_bytes());
    bytes.extend_from_slice(&48_000_u32.to_le_bytes());
    bytes.extend_from_slice(&96_000_u32.to_le_bytes());
    bytes.extend_from_slice(&2_u16.to_le_bytes());
    bytes.extend_from_slice(&16_u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_bytes.to_le_bytes());
    bytes.resize(44 + data_bytes as usize, 0);
    fs::write(path, bytes).unwrap();
}

fn audio_timeline(path: &str, source_end: u64, end_frame: u64) -> Value {
    json!({
        "sample_rate": 48000,
        "channels": 1,
        "assets": [{"id": "voice", "path": path}],
        "tracks": [{
            "id": "voice-track",
            "asset": "voice",
            "start_frame": 0,
            "end_frame": end_frame,
            "source_start_sample": 0,
            "source_end_sample": source_end,
            "gain": 1.0,
            "fade_in_samples": 0,
            "fade_out_samples": 0,
            "loop": false,
            "channel_map": [[1.0]]
        }],
        "word_cues": [{"text": "hello", "start_sample": 0, "end_sample": 100}]
    })
}

fn write_request(root: &TestRoot, name: &str, request: &Value) -> PathBuf {
    let path = root.path(&format!("{name}.json"));
    fs::write(&path, serde_json::to_vec(request).unwrap()).unwrap();
    path
}

fn edit(root: &TestRoot, source: &Path, request: &Path, output: &Path) -> Output {
    run(
        root,
        &[
            "edit",
            source.to_str().unwrap(),
            "--ops",
            request.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ],
    )
}

#[test]
fn edit_media_publishes_typed_audio_and_layer_edits() {
    let root = TestRoot::new();
    let (source, scene, original_bytes) = make_project(&root);
    let project_dir = source.parent().unwrap();
    let asset_dir = project_dir.join("audio");
    fs::create_dir_all(&asset_dir).unwrap();
    write_pcm16_mono_wav(&asset_dir.join("voice.wav"), 48_000);

    let duration = scene["duration_frames"].as_u64().unwrap();
    let layer = &scene["layers"][0];
    let layer_id = layer["id"].as_str().unwrap();
    let request = json!({
        "version": 1,
        "operations": [
            {"type": "replace_audio", "audio": audio_timeline("audio/voice.wav", 48_000, 30)},
            {"type": "replace_layer_content", "id": layer_id, "content": layer["content"]},
            {"type": "set_layer_window", "id": layer_id, "start_frame": 0, "end_frame": null},
            {"type": "set_duration", "duration_frames": duration}
        ]
    });
    let request_path = write_request(&root, "valid-edit", &request);
    let output_path = project_dir.join("scene-media-edited.json");
    let response = success(edit(&root, &source, &request_path, &output_path));

    assert_eq!(response["changed"], true);
    assert_eq!(response["operations"], 4);
    assert_eq!(fs::read(&source).unwrap(), original_bytes);
    let edited: Value = serde_json::from_slice(&fs::read(&output_path).unwrap()).unwrap();
    assert_eq!(edited["audio"]["sample_rate"], 48_000);
    assert_eq!(edited["audio"]["channels"], 1);
    assert_eq!(edited["audio"]["assets"][0]["path"], "audio/voice.wav");
    assert_eq!(edited["audio"]["tracks"][0]["source_end_sample"], 48_000);
    assert_eq!(edited["audio"]["word_cues"][0]["text"], "hello");
    assert_eq!(edited["layers"][0]["content"], layer["content"]);
    assert_eq!(edited["layers"][0]["start_frame"], 0);
    assert_eq!(edited["layers"][0]["end_frame"], Value::Null);
    assert_eq!(edited["duration_frames"], duration);
    success(run(&root, &["validate", output_path.to_str().unwrap()]));

    // Removing the timeline is also a typed media operation and must publish a valid scene.
    let remove_request = write_request(
        &root,
        "remove-audio",
        &json!({"version": 1, "operations": [{"type": "remove_audio"}]}),
    );
    let removed_path = project_dir.join("scene-without-audio.json");
    success(edit(&root, &output_path, &remove_request, &removed_path));
    let removed: Value = serde_json::from_slice(&fs::read(removed_path).unwrap()).unwrap();
    assert!(removed.get("audio").is_none() || removed["audio"].is_null());
}

#[test]
fn edit_media_rejects_bad_assets_paths_trims_and_late_operations_transactionally() {
    let root = TestRoot::new();
    let (source, _scene, original_bytes) = make_project(&root);
    let project_dir = source.parent().unwrap();
    let asset_dir = project_dir.join("audio");
    fs::create_dir_all(&asset_dir).unwrap();
    write_pcm16_mono_wav(&asset_dir.join("good.wav"), 48_000);
    fs::write(asset_dir.join("truncated.wav"), b"RIFF\x24\0\0\0WAVEfmt ").unwrap();

    let cases = [
        (
            "missing-audio",
            audio_timeline("audio/missing.wav", 48_000, 30),
        ),
        (
            "truncated-audio",
            audio_timeline("audio/truncated.wav", 48_000, 30),
        ),
        ("unsafe-path", audio_timeline("../outside.wav", 48_000, 30)),
        (
            "trim-past-wav",
            audio_timeline("audio/good.wav", 48_001, 30),
        ),
    ];
    for (name, audio) in cases {
        let request = write_request(
            &root,
            name,
            &json!({"version": 1, "operations": [{"type": "replace_audio", "audio": audio}]}),
        );
        let output_path = project_dir.join(format!("{name}-output.json"));
        let rejected = edit(&root, &source, &request, &output_path);
        assert!(!rejected.status.success(), "invalid media accepted: {name}");
        assert!(
            !output_path.exists(),
            "failed edit published output: {name}"
        );
        assert_eq!(
            fs::read(&source).unwrap(),
            original_bytes,
            "source changed: {name}"
        );
    }

    // A valid first edit followed by a missing layer must discard the entire candidate.
    let late_request = write_request(
        &root,
        "late-invalid-operation",
        &json!({
            "version": 1,
            "operations": [
                {"type": "replace_audio", "audio": audio_timeline("audio/good.wav", 48_000, 30)},
                {"type": "remove_layer", "id": "missing-layer"}
            ]
        }),
    );
    let late_output = project_dir.join("late-invalid-output.json");
    assert!(
        !edit(&root, &source, &late_request, &late_output)
            .status
            .success()
    );
    assert!(!late_output.exists());
    assert_eq!(fs::read(&source).unwrap(), original_bytes);
}

#[test]
fn set_layer_window_requires_end_key_but_accepts_explicit_null() {
    let root = TestRoot::new();
    let (source, scene, original_bytes) = make_project(&root);
    let project_dir = source.parent().unwrap();
    let layer_id = scene["layers"][0]["id"].as_str().unwrap();

    let explicit_null = write_request(
        &root,
        "explicit-null-window",
        &json!({
            "version": 1,
            "operations": [{"type": "set_layer_window", "id": layer_id, "start_frame": 0, "end_frame": null}]
        }),
    );
    let explicit_output = project_dir.join("explicit-null-output.json");
    success(edit(&root, &source, &explicit_null, &explicit_output));
    let edited: Value = serde_json::from_slice(&fs::read(explicit_output).unwrap()).unwrap();
    assert_eq!(edited["layers"][0]["end_frame"], Value::Null);

    // Build raw JSON so the required nullable end_frame field is truly absent.
    let missing_end = root.path("missing-end-window.json");
    fs::write(
        &missing_end,
        format!(
            r#"{{"version":1,"operations":[{{"type":"set_layer_window","id":"{layer_id}","start_frame":0}}]}}"#
        ),
    )
    .unwrap();
    let missing_output = project_dir.join("missing-end-output.json");
    assert!(
        !edit(&root, &source, &missing_end, &missing_output)
            .status
            .success()
    );
    assert!(!missing_output.exists());
    assert_eq!(fs::read(&source).unwrap(), original_bytes);
}
