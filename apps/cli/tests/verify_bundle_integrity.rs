use serde_json::{Value, json};
use std::{fs, process::Command};

#[test]
fn cli_checks_explicit_files_and_rejects_tampering() {
    // Keep the integration fixture under the caller's configured temporary directory.
    let root = std::env::temp_dir().join(format!("rve-bundle-cli-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let video = root.join("video.bin");
    let audio = root.join("audio.bin");
    let manifest = root.join("sync.json");
    fs::write(&video, b"test video").unwrap();
    fs::write(&audio, b"test audio").unwrap();
    let data = json!({
        "format": "rve-sync-v1",
        "video": {"path": "/untrusted/video", "blake3": blake3::hash(b"test video").to_hex().to_string(),
            "fps": {"numerator":30000,"denominator":1001}, "frames":150,
            "pts_origin":{"value":0,"timescale":30000}},
        "audio": {"path": "/untrusted/audio", "blake3": blake3::hash(b"test audio").to_hex().to_string(),
            "sample_rate":44100,"channels":2,"sample_frames":220720,
            "sample_origin":0,"boundary_rounding":"floor"}
    });
    fs::write(&manifest, serde_json::to_vec(&data).unwrap()).unwrap();
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("verify-bundle-integrity")
            .arg(&manifest)
            .arg("--video")
            .arg(&video)
            .arg("--audio")
            .arg(&audio)
            .output()
            .unwrap()
    };
    let result = run();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(
        report["scope"],
        "explicit-file-blake3-and-manifest-clock-only"
    );
    assert_eq!(report["sample_frames"], 220720);
    // WAV decoding requires an explicit budget and rejects hash-matching fake bytes.
    let wav_run = |budget: Option<&str>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rve"));
        command
            .arg("verify-bundle-integrity")
            .arg(&manifest)
            .arg("--video")
            .arg(&video)
            .arg("--audio")
            .arg(&audio)
            .arg("--verify-wav")
            .arg("--wav-snapshot-dir")
            .arg(&root);
        if let Some(value) = budget {
            command.args(["--max-wav-bytes", value]);
        }
        command.output().unwrap()
    };
    assert!(!wav_run(None).status.success());
    assert!(!wav_run(Some("1024")).status.success());
    let no_snapshot = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("verify-bundle-integrity")
        .arg(&manifest)
        .arg("--video")
        .arg(&video)
        .arg("--audio")
        .arg(&audio)
        .args(["--verify-wav", "--max-wav-bytes", "1024"])
        .output()
        .unwrap();
    assert!(!no_snapshot.status.success());
    assert!(String::from_utf8_lossy(&no_snapshot.stderr).contains("--wav-snapshot-dir"));
    // The CLI must pass the caller's selected manifest budget to the verifier.
    let limited = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("verify-bundle-integrity")
        .arg(&manifest)
        .arg("--video")
        .arg(&video)
        .arg("--audio")
        .arg(&audio)
        .args(["--max-manifest-bytes", "1"])
        .output()
        .unwrap();
    assert!(!limited.status.success());
    fs::write(&audio, b"tampered").unwrap();
    assert!(!run().status.success());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cli_opt_in_checks_real_wav_even_when_modified_file_hash_matches() {
    // A valid two-frame stereo PCM file lets this exercise the real CLI decode path.
    let root = std::env::temp_dir().join(format!("rve-bundle-wav-cli-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let video = root.join("video.bin");
    let audio = root.join("audio.wav");
    let manifest = root.join("sync.json");
    fs::write(&video, b"video").unwrap();
    let mut wav = b"RIFF".to_vec();
    wav.extend_from_slice(&44u32.to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&48_000u32.to_le_bytes());
    wav.extend_from_slice(&192_000u32.to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&8u32.to_le_bytes());
    wav.extend_from_slice(&[0u8; 8]);
    let mut data = json!({
        "format":"rve-sync-v1",
        "video":{"blake3":blake3::hash(b"video").to_hex().to_string(),
            "fps":{"numerator":24000,"denominator":1},"frames":1,
            "pts_origin":{"value":0,"timescale":24000}},
        "audio":{"blake3":"", "sample_rate":48000,"channels":2,"sample_frames":2,
            "sample_origin":0,"boundary_rounding":"floor"}
    });
    let publish = |bytes: &[u8], document: &mut Value| {
        fs::write(&audio, bytes).unwrap();
        document["audio"]["blake3"] = json!(blake3::hash(bytes).to_hex().to_string());
        fs::write(&manifest, serde_json::to_vec(document).unwrap()).unwrap();
    };
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("verify-bundle-integrity")
            .arg(&manifest)
            .arg("--video")
            .arg(&video)
            .arg("--audio")
            .arg(&audio)
            .args(["--verify-wav", "--max-wav-bytes", "1024"])
            .arg("--wav-snapshot-dir")
            .arg(&root)
            .output()
            .unwrap()
    };
    publish(&wav, &mut data);
    let result = run();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["wav_verified"], true);
    assert_eq!(report["wav_snapshot_verified"], true);
    assert_eq!(report["sample_frames"], 2);

    // Re-hashing the altered file isolates WAV metadata checking from the hash check.
    wav[24..28].copy_from_slice(&44_100u32.to_le_bytes());
    wav[28..32].copy_from_slice(&176_400u32.to_le_bytes());
    publish(&wav, &mut data);
    assert!(!run().status.success());
    // Success and decode failures must release their marked private captures.
    assert!(
        !fs::read_dir(&root)
            .unwrap()
            .map(Result::unwrap)
            .any(|entry| entry
                .file_name()
                .to_string_lossy()
                .starts_with(".rve-audio-"))
    );
    wav.truncate(48);
    publish(&wav, &mut data);
    assert!(!run().status.success());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cli_combines_captured_video_timing_and_wav_and_cleans_failures() {
    // Reuse existing media; no encoder or renderer is invoked by this test.
    let retained = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/skill-audio-current-v1/project-sync");
    let root = std::env::temp_dir().join(format!("rve-bundle-video-cli-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let video = root.join("video.mp4");
    let audio = root.join("audio.wav");
    let manifest = root.join("sync.json");
    fs::copy(retained.join("video.mp4"), &video).unwrap();
    fs::copy(retained.join("audio.wav"), &audio).unwrap();
    let mut data: Value =
        serde_json::from_slice(&fs::read(retained.join("sync.json")).unwrap()).unwrap();
    fs::write(&manifest, serde_json::to_vec(&data).unwrap()).unwrap();
    let run = |budget: Option<&str>, scratch: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rve"));
        command
            .arg("verify-bundle-integrity")
            .arg(&manifest)
            .arg("--video")
            .arg(&video)
            .arg("--audio")
            .arg(&audio)
            .args([
                "--verify-video-timing",
                "--verify-wav",
                "--max-wav-bytes",
                "1048576",
            ])
            .arg("--wav-snapshot-dir")
            .arg(&root);
        if let Some(bytes) = budget {
            command.args(["--max-video-bytes", bytes]);
        }
        if scratch {
            command.arg("--video-snapshot-dir").arg(&root);
        }
        command.output().unwrap()
    };
    assert!(!run(None, true).status.success());
    assert!(!run(Some("1048576"), false).status.success());
    let good = run(Some("1048576"), true);
    assert!(
        good.status.success(),
        "{}",
        String::from_utf8_lossy(&good.stderr)
    );
    let report: Value = serde_json::from_slice(&good.stdout).unwrap();
    assert_eq!(report["video_snapshot_verified"], true);
    assert_eq!(report["video_timing_verified"], true);
    assert_eq!(report["wav_snapshot_verified"], true);
    // Combined verification decodes WAV even though AV1 is only inspected as a container.
    assert!(
        report["limitations"]
            .as_str()
            .unwrap()
            .contains("does not decode AV1,")
    );
    assert!(!report["limitations"].as_str().unwrap().contains("or audio"));
    assert_eq!(report["video_timing"]["declared_samples"], 150);
    assert_eq!(report["sample_frames"], 220720);
    // Container-only inspection must state explicitly that it did not decode audio.
    let timing_only = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("verify-bundle-integrity")
        .arg(&manifest)
        .arg("--video")
        .arg(&video)
        .arg("--audio")
        .arg(&audio)
        .args(["--verify-video-timing", "--max-video-bytes", "1048576"])
        .arg("--video-snapshot-dir")
        .arg(&root)
        .output()
        .unwrap();
    assert!(timing_only.status.success());
    let report: Value = serde_json::from_slice(&timing_only.stdout).unwrap();
    assert!(report["limitations"].as_str().unwrap().contains("or audio"));
    assert!(report.get("wav_verified").is_none());
    assert!(!run(Some("1"), true).status.success());
    // A matching hash cannot excuse a damaged declared duration.
    let mut bytes = fs::read(&video).unwrap();
    let trun = bytes.windows(4).position(|v| v == b"trun").unwrap();
    bytes[trun + 16..trun + 20].copy_from_slice(&1000u32.to_be_bytes());
    fs::write(&video, &bytes).unwrap();
    data["video"]["blake3"] = json!(blake3::hash(&bytes).to_hex().to_string());
    fs::write(&manifest, serde_json::to_vec(&data).unwrap()).unwrap();
    let bad = run(Some("1048576"), true);
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("sample duration mismatch"));
    assert!(
        !fs::read_dir(&root)
            .unwrap()
            .map(Result::unwrap)
            .any(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                name.starts_with(".rve-bundle-") || name.starts_with(".rve-audio-")
            })
    );
    fs::remove_dir_all(root).unwrap();
}
