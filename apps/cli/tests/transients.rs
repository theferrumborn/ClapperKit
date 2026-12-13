//! Root-mix CLI coverage with real opposite-polarity PCM and a fractional frame clock.

use std::{
    fs,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn analyzes_real_stereo_mix_and_reports_exact_sample_frame_errors() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!("transient-cli-{}-{nonce}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let frames = 3203_u32;
    let bytes = frames * 4;
    let mut wav = Vec::new();
    // Little-endian stereo PCM16: impulses occur at a v1 window boundary and the final sample.
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&48_000_u32.to_le_bytes());
    wav.extend_from_slice(&192_000_u32.to_le_bytes());
    wav.extend_from_slice(&4_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&bytes.to_le_bytes());
    for index in 0..frames {
        let amplitude: i16 = if [16, 1602, 3202].contains(&index) {
            16384
        } else {
            0
        };
        wav.extend_from_slice(&amplitude.to_le_bytes());
        wav.extend_from_slice(&(-amplitude).to_le_bytes());
    }
    fs::write(root.join("source.wav"), wav).unwrap();
    let mut scene = serde_json::json!({"schema_version":3,"name":"transient-cli","width":16,"height":16,
        "fps":{"numerator":30000,"denominator":1001},"duration_frames":2,"background":[0,0,0,1],"fonts":[],"layers":[],
        "audio":{"sample_rate":48000,"channels":2,"assets":[{"id":"source","path":"source.wav"}],
        "tracks":[{"id":"track","asset":"source","start_frame":0,"end_frame":2,"source_start_sample":0,
            "source_end_sample":frames,"gain":1.0,"channel_map":[[1.0,0.0],[0.0,1.0]]}],"word_cues":[]}});
    let path = root.join("scene.json");
    fs::write(&path, serde_json::to_vec(&scene).unwrap()).unwrap();
    let invoke = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("analyze-transients")
            .arg(&path)
            .args([
                "--threshold",
                "0.4",
                "--release-threshold",
                "0.1",
                "--refractory-samples",
                "1",
            ])
            .args(args)
            .output()
            .unwrap()
    };
    let full = invoke(&[]);
    assert!(
        full.status.success(),
        "{}",
        String::from_utf8_lossy(&full.stderr)
    );
    let result: serde_json::Value = serde_json::from_slice(&full.stdout).unwrap();
    assert_eq!(result["analysis_version"], 2);
    assert_eq!(result["analyzed_samples"], frames);
    assert_eq!(result["complete"], true);
    assert_eq!(result["total_events"], 3);
    let events = result["events"].as_array().unwrap();
    assert_eq!(
        events
            .iter()
            .map(|event| event["sample"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        vec![16, 1602, 3202]
    );
    assert_eq!(events[1]["frame"], 1);
    assert_eq!(
        events[1]["frame_minus_sample"],
        serde_json::json!({"negative":true,"numerator":"12000","denominator":30000})
    );
    assert_eq!(events[2]["frame"], 2);
    // Nearest may land just beyond the last playable frame; it is reported, not clamped.
    assert_eq!(events[1]["within_scene"], true);
    assert_eq!(events[2]["within_scene"], false);
    assert_eq!(
        events[2]["frame_minus_sample"],
        serde_json::json!({"negative":false,"numerator":"36000","denominator":30000})
    );
    let floor = invoke(&["--rounding", "floor"]);
    assert!(floor.status.success());
    let floor_value: serde_json::Value = serde_json::from_slice(&floor.stdout).unwrap();
    assert_eq!(floor_value["events"][2]["frame"], 1);
    assert_eq!(floor_value["events"][2]["within_scene"], true);
    assert_eq!(
        floor_value["events"][2]["frame_minus_sample"],
        serde_json::json!({"negative":true,"numerator":"48012000","denominator":30000})
    );
    let prefix = invoke(&["--max-samples", "16"]);
    let value: serde_json::Value = serde_json::from_slice(&prefix.stdout).unwrap();
    assert!(prefix.status.success());
    assert_eq!(value["analyzed_samples"], 16);
    assert_eq!(value["complete"], false);
    assert_eq!(value["total_events"], 0);
    let truncated = invoke(&["--max-events", "1"]);
    let value: serde_json::Value = serde_json::from_slice(&truncated.stdout).unwrap();
    assert!(truncated.status.success());
    assert_eq!(value["total_events"], 3);
    assert_eq!(value["truncated"], true);
    assert_eq!(value["events"].as_array().unwrap().len(), 1);
    // The old mono FFT remains version 1 and intentionally cancels these channels.
    let legacy = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("analyze-audio")
        .arg(&path)
        .args(["--fft-size", "16"])
        .output()
        .unwrap();
    assert!(legacy.status.success());
    let value: serde_json::Value = serde_json::from_slice(&legacy.stdout).unwrap();
    assert_eq!(value["analysis_version"], 1);
    assert_eq!(value["analysis"]["onset_count"], 0);
    // V3 uses overlapping channel-wise spectra, so the same opposite-polarity impulses survive.
    let spectral = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("analyze-spectral-onsets")
        .arg(&path)
        .args([
            "--fft-size",
            "16",
            "--threshold",
            "0.0001",
            "--refractory-samples",
            "16",
        ])
        .output()
        .unwrap();
    assert!(
        spectral.status.success(),
        "{}",
        String::from_utf8_lossy(&spectral.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&spectral.stdout).unwrap();
    assert_eq!(value["analysis_version"], 3);
    assert_eq!(value["hop_samples"], 8);
    assert_eq!(value["complete"], true);
    assert!(
        value["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| { (8..=24).contains(&event["sample"].as_u64().unwrap()) })
    );
    // Explicit names bind the first two distinct root-frame suggestions for Compiler1.
    let named = |names: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("analyze-spectral-onsets")
            .arg(&path)
            .args([
                "--fft-size",
                "16",
                "--threshold",
                "0.0001",
                "--refractory-samples",
                "16",
            ])
            .args(names)
            .output()
            .unwrap()
    };
    let mapped = named(&["--event-name", "draw_start", "--event-name", "draw_end"]);
    assert!(
        mapped.status.success(),
        "{}",
        String::from_utf8_lossy(&mapped.stderr)
    );
    let mapped: serde_json::Value = serde_json::from_slice(&mapped.stdout).unwrap();
    assert_eq!(
        mapped["recipe_event_clock"],
        serde_json::json!({"kind": "root_frames", "fps": {"numerator": 30000, "denominator": 1001}, "duration_frames": 2})
    );
    assert_eq!(
        mapped["recipe_events"],
        serde_json::json!({"draw_start": 0, "draw_end": 1})
    );
    // Use the suggested events in the real line recipe with matching root FPS and duration.
    let project_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut long_scene = scene.clone();
    long_scene["duration_frames"] = 120.into();
    let long_path = root.join("long.scene.json");
    fs::write(&long_path, serde_json::to_vec(&long_scene).unwrap()).unwrap();
    let analyzed = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("analyze-spectral-onsets")
        .arg(&long_path)
        .args([
            "--fft-size",
            "16",
            "--threshold",
            "0.0001",
            "--refractory-samples",
            "16",
            "--event-name",
            "draw_start",
            "--event-name",
            "draw_end",
        ])
        .output()
        .unwrap();
    assert!(
        analyzed.status.success(),
        "{}",
        String::from_utf8_lossy(&analyzed.stderr)
    );
    let analyzed: serde_json::Value = serde_json::from_slice(&analyzed.stdout).unwrap();
    let mut request: serde_json::Value = serde_json::from_slice(
        &fs::read(project_root.join("examples/line-recipes/ridge-timed.request.json")).unwrap(),
    )
    .unwrap();
    request["canvas"]["fps"] = scene["fps"].clone();
    request["timeline"]["events"]["draw_start"] = analyzed["recipe_events"]["draw_start"].clone();
    request["timeline"]["events"]["draw_end"] = analyzed["recipe_events"]["draw_end"].clone();
    let request_path = root.join("request.json");
    fs::write(&request_path, serde_json::to_vec(&request).unwrap()).unwrap();
    fs::create_dir_all(root.join("assets/fonts")).unwrap();
    fs::copy(
        project_root.join("examples/line-recipes/assets/ridge.svg"),
        root.join("assets/ridge.svg"),
    )
    .unwrap();
    fs::copy(
        project_root.join("examples/line-recipes/assets/fonts/NotoSans-Regular.ttf"),
        root.join("assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let compiled = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["styles", "compile"])
        .arg(project_root.join("presets/recipes/line-study-v1.json"))
        .arg(&request_path)
        .arg("--timing")
        .arg(project_root.join("presets/recipes/line-study-timing-v1.json"))
        .arg("--output")
        .arg(root.join("compiled.scene.json"))
        .output()
        .unwrap();
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let compiled_scene: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("compiled.scene.json")).unwrap()).unwrap();
    let drawing = compiled_scene["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|layer| layer["id"] == "r.ridge.drawing")
        .unwrap();
    let keys = &drawing["content"]["shape"]["reveal"]["keyframes"];
    assert_eq!(keys[0]["frame"], analyzed["recipe_events"]["draw_start"]);
    assert_eq!(keys[1]["frame"], analyzed["recipe_events"]["draw_end"]);
    for args in [
        vec!["--event-name", "x", "--event-name", "x"],
        vec!["--event-name", "bad.name"],
        vec![
            "--event-name",
            "a",
            "--event-name",
            "b",
            "--event-name",
            "c",
        ],
    ] {
        let rejected = named(&args);
        assert!(!rejected.status.success());
        assert!(rejected.stdout.is_empty());
    }
    // The detector sees the root mix; an earlier mono matrix can cancel both channels.
    scene["audio"]["channels"] = 1.into();
    scene["audio"]["tracks"][0]["channel_map"] = serde_json::json!([[0.5, 0.5]]);
    fs::write(&path, serde_json::to_vec(&scene).unwrap()).unwrap();
    let mono = invoke(&[]);
    assert!(
        mono.status.success(),
        "{}",
        String::from_utf8_lossy(&mono.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&mono.stdout).unwrap();
    assert_eq!(value["total_events"], 0);
    let bad = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "analyze-transients",
            "/no/such/scene",
            "--threshold",
            "0.4",
            "--release-threshold",
            "0.5",
            "--refractory-samples",
            "1",
        ])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("invalid transient thresholds"));
    fs::remove_dir_all(root).unwrap();
}
