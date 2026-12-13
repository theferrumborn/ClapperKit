//! Exercise the opt-in grid through a real PCM root mix and preserve legacy JSON.
use std::{
    fs,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn spectral_grid_is_opt_in_and_finds_a_synthetic_kick_period() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!("tempo-grid-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let frames = 64_000_u32;
    let bytes = frames * 2;
    let mut wav = Vec::new();
    // Generate decaying low-frequency kicks with one omitted attack and a weak accent.
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&8_000_u32.to_le_bytes());
    wav.extend_from_slice(&16_000_u32.to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&bytes.to_le_bytes());
    for i in 0..frames {
        let offset = i % 4_000;
        let beat = i / 4_000;
        let value = if offset < 400 && beat != 6 {
            let t = offset as f64 / 8_000.0;
            let accent = if beat == 3 { 0.35 } else { 0.8 };
            accent * (-t * 45.0).exp() * (2.0 * std::f64::consts::PI * 100.0 * t).sin()
        } else {
            0.0
        };
        wav.extend_from_slice(&((value * 32767.0) as i16).to_le_bytes());
    }
    fs::write(root.join("source.wav"), wav).unwrap();
    let scene = serde_json::json!({"schema_version":3,"name":"tempo-test","width":16,"height":16,
        "fps":{"numerator":1,"denominator":1},"duration_frames":8,"background":[0,0,0,1],"fonts":[],"layers":[],
        "audio":{"sample_rate":8000,"channels":1,"assets":[{"id":"source","path":"source.wav"}],
        "tracks":[{"id":"track","asset":"source","start_frame":0,"end_frame":8,"source_start_sample":0,
        "source_end_sample":frames,"gain":1.0,"channel_map":[[1.0]]}],"word_cues":[]}});
    let path = root.join("scene.json");
    fs::write(&path, serde_json::to_vec(&scene).unwrap()).unwrap();
    let invoke = |args: &[&str]| {
        let result = Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("analyze-spectral-onsets")
            .arg(&path)
            .args([
                "--fft-size",
                "256",
                "--threshold",
                "0.0001",
                "--refractory-samples",
                "1500",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&result.stdout).unwrap()
    };
    let legacy = invoke(&[]);
    assert!(legacy.get("tempo_grid").is_none());
    assert!(legacy.get("spectral_peaks").is_none());
    let selected = invoke(&["--peak-radius-samples", "5000"]);
    assert_eq!(selected["events"], legacy["events"]);
    assert_eq!(selected["spectral_peaks"]["radius_samples"], 5000);
    assert_eq!(selected["spectral_peaks"]["analysis_complete"], true);
    assert_eq!(selected["spectral_peaks"]["refractory_filtered"], true);
    let all = legacy["events"].as_array().unwrap();
    let selected_peaks = selected["spectral_peaks"]["events"].as_array().unwrap();
    assert!(!selected_peaks.is_empty() && selected_peaks.len() < all.len());
    // Independently check the winning strength and earliest tie in each actual window.
    for peak in selected_peaks {
        let sample = peak["sample"].as_u64().unwrap();
        let strength = peak["strength"].as_f64().unwrap();
        assert!(all.iter().all(|candidate| {
            let other = candidate["sample"].as_u64().unwrap();
            let value = candidate["strength"].as_f64().unwrap();
            other.abs_diff(sample) > 5000
                || value < strength
                || (value == strength && other >= sample)
        }));
    }
    // The same local-maxima list can drive both named events and tempo analysis,
    // while the original crossing list remains available and unchanged.
    let peak_driven = invoke(&[
        "--peak-radius-samples",
        "5000",
        "--event-name",
        "first",
        "--event-use-peaks",
        "--tempo-grid",
        "--tempo-use-peaks",
    ]);
    assert_eq!(peak_driven["events"], legacy["events"]);
    assert_eq!(peak_driven["recipe_event_source"], "spectral_local_peaks");
    assert_eq!(
        peak_driven["recipe_events"]["first"],
        selected_peaks[0]["frame"]
    );
    assert_eq!(peak_driven["tempo_grid"]["source"], "spectral_local_peaks");
    assert_eq!(
        peak_driven["tempo_grid"]["available_selected_onsets"],
        selected_peaks.len()
    );
    assert_eq!(peak_driven["tempo_grid"]["prefix_truncated"], false);
    let local = invoke(&[
        "--peak-radius-samples",
        "0",
        "--tempo-grid",
        "--tempo-use-peaks",
        "--tempo-local-windows",
        "1",
    ]);
    // The local view is opt-in and exposes hypotheses, not fabricated beat labels.
    assert!(peak_driven.get("tempo_local_windows").is_none());
    assert_eq!(local["tempo_local_windows"]["window_onsets"], 32);
    assert_eq!(local["tempo_local_windows"]["step_onsets"], 16);
    let window = &local["tempo_local_windows"]["windows"][0];
    assert_eq!(window["onset_start_index"], 0);
    assert!(
        window["hypotheses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|candidate| {
                candidate["interval_samples"]
                    .as_u64()
                    .unwrap()
                    .abs_diff(4000)
                    < 160
            })
    );
    assert!(window.get("positions").is_none());
    let page = |start: Option<&str>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rve"));
        command.arg("analyze-spectral-onsets").arg(&path).args([
            "--fft-size",
            "256",
            "--threshold",
            "0.0001",
            "--refractory-samples",
            "0",
            "--peak-radius-samples",
            "0",
            "--max-events",
            "40",
            "--tempo-grid",
            "--tempo-use-peaks",
            "--tempo-local-windows",
            "1",
        ]);
        if let Some(start) = start {
            command.args(["--tempo-local-start-index", start]);
        }
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    // Paginating the stored prefix keeps the deliberate overlap and reports lost input.
    let a = page(None);
    let b = page(Some("16"));
    assert_eq!(a["tempo_local_windows"]["input_truncated"], true);
    assert_eq!(a["tempo_local_windows"]["next_onset_index"], 16);
    assert_eq!(
        b["tempo_local_windows"]["windows"][0]["onset_start_index"],
        16
    );
    assert_eq!(b["tempo_local_windows"]["next_onset_index"], 32);
    for extra in [
        vec!["--tempo-local-windows", "0"],
        vec![
            "--tempo-local-windows",
            "1",
            "--tempo-local-start-index",
            "16385",
        ],
    ] {
        let status = Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("analyze-spectral-onsets")
            .arg(&path)
            .args([
                "--threshold",
                "0.0001",
                "--refractory-samples",
                "0",
                "--peak-radius-samples",
                "0",
                "--tempo-grid",
                "--tempo-use-peaks",
            ])
            .args(extra)
            .output()
            .unwrap();
        assert!(!status.status.success());
    }
    let capped_peak_driven = invoke(&[
        "--peak-radius-samples",
        "5000",
        "--tempo-grid",
        "--tempo-use-peaks",
        "--max-events",
        "4",
    ]);
    assert_eq!(capped_peak_driven["tempo_grid"]["prefix_truncated"], true);
    let truncated_peaks = invoke(&["--peak-radius-samples", "5000", "--max-events", "4"]);
    assert_eq!(truncated_peaks["spectral_peaks"]["input_truncated"], true);
    let grid = invoke(&["--tempo-grid"]);
    assert_eq!(legacy["events"], grid["events"]);
    assert_eq!(grid["tempo_grid"]["analysis_complete"], true);
    assert!(
        grid["tempo_grid"]["hypotheses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| {
                h["interval_samples"].as_u64().unwrap().abs_diff(4_000) < 160
                    && h["matched_onsets"].as_u64().unwrap() >= 12
            })
    );
    let rank = grid["tempo_grid"]["hypotheses"]
        .as_array()
        .unwrap()
        .iter()
        .position(|h| h["interval_samples"].as_u64().unwrap().abs_diff(4_000) < 160)
        .unwrap();
    let rank_string = rank.to_string();
    let mapped = invoke(&[
        "--tempo-grid",
        "--tempo-positions",
        "3",
        "--tempo-candidate",
        &rank_string,
    ]);
    assert_eq!(mapped["events"], legacy["events"]);
    let prediction = &mapped["tempo_grid_positions"];
    assert_eq!(prediction["version"], 1);
    let values = prediction["positions"].as_array().unwrap();
    assert_eq!(values.len(), 3);
    assert_eq!(prediction["candidate_index"], rank);
    assert_eq!(prediction["truncated"], true);
    assert_eq!(prediction["frame_collisions"], true);
    let period = mapped["tempo_grid"]["hypotheses"][rank]["interval_samples"]
        .as_u64()
        .unwrap();
    for pair in values.windows(2) {
        assert_eq!(
            pair[1]["sample"].as_u64().unwrap() - pair[0]["sample"].as_u64().unwrap(),
            period
        );
    }
    assert!(values.iter().all(|v| v["within_scene"] == true));
    let capped = invoke(&["--tempo-grid", "--max-events", "4"]);
    assert_eq!(capped["tempo_grid"]["used_onsets"], 4);
    assert_eq!(capped["tempo_grid"]["prefix_truncated"], true);
    // The projection must be explicitly tied to a selected tempo-analysis run.
    let invalid = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("analyze-spectral-onsets")
        .arg(&path)
        .args([
            "--threshold",
            "0.001",
            "--refractory-samples",
            "100",
            "--tempo-positions",
            "1",
        ])
        .output()
        .unwrap();
    assert!(!invalid.status.success());
    for flag in ["--tempo-use-peaks", "--event-use-peaks"] {
        // Peak-driven consumers require an explicitly configured peak window.
        let invalid = Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("analyze-spectral-onsets")
            .arg(&path)
            .args(["--threshold", "0.001", "--refractory-samples", "100", flag])
            .output()
            .unwrap();
        assert!(!invalid.status.success());
    }
    fs::remove_dir_all(root).unwrap();
}
