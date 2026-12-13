//! Independently decode fractional-frame-rate AV1/PCM transitions and inspect each sample.
use serde_json::json;
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

fn value_a(n: u64) -> i16 {
    9000 + (n % 701) as i16
}
fn value_b(n: u64) -> i16 {
    -6000 + (n % 503) as i16
}
fn write_wav(path: &Path, value: fn(u64) -> i16) {
    let frames = 16_016u32;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + frames * 2).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&48_000u32.to_le_bytes());
    wav.extend_from_slice(&96_000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(frames * 2).to_le_bytes());
    for n in 0..frames {
        wav.extend_from_slice(&value(u64::from(n)).to_le_bytes());
    }
    fs::write(path, wav).unwrap();
}

#[test]
fn muxed_transition_preserves_trimmed_fractional_audio_clock() {
    if std::env::var_os("RVE_VERIFY_TRANSITION_AUDIO").is_none() {
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "transition-audio-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir_all(&root).unwrap();
    write_wav(&root.join("a.wav"), value_a);
    write_wav(&root.join("b.wav"), value_b);
    let scene = |asset| {
        json!({"schema_version":3,"name":"audio transition","width":32,"height":24,
        "fps":{"numerator":30000,"denominator":1001},"duration_frames":10,"background":[0.1,0.2,0.3,1],
        "fonts":[],"layers":[],"audio":{"sample_rate":48000,"channels":1,
          "assets":[{"id":"a","path":asset}],"tracks":[{"id":"track","asset":"a","start_frame":0,"end_frame":10,
          "channel_map":[[1]]}],"word_cues":[]}})
    };
    fs::write(
        root.join("a.json"),
        serde_json::to_vec(&scene("a.wav")).unwrap(),
    )
    .unwrap();
    fs::write(
        root.join("b.json"),
        serde_json::to_vec(&scene("b.wav")).unwrap(),
    )
    .unwrap();
    let manifest = root.join("timeline.json");
    fs::write(
        &manifest,
        serde_json::to_vec(&json!({"version":1,
        "from":{"scene":"a.json","start_frame":1,"duration_frames":6},
        "to":{"scene":"b.json","start_frame":2,"duration_frames":6},"transition_frames":4}))
        .unwrap(),
    )
    .unwrap();
    let video = root.join("video.mp4");
    let protected = root.join("a.wav");
    let before = fs::read(&protected).unwrap();
    let guard = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("transition-render")
        .args(["--video-codec", "av1"])
        .arg(&manifest)
        .args(["--output", protected.to_str().unwrap(), "--backend", "cpu"])
        .output()
        .unwrap();
    assert!(!guard.status.success());
    assert_eq!(fs::read(&protected).unwrap(), before);
    let backend = if std::env::var_os("RVE_VERIFY_TRANSITION_GPU").is_some() {
        "gpu"
    } else {
        "cpu"
    };
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("transition-render")
        .args(["--video-codec", "av1"])
        .arg(&manifest)
        .args(["--output", video.to_str().unwrap(), "--backend", backend])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    // Decode actual output in-process, retaining every timestamp.
    let verified_video = rve_media_oracle::Media::read(&video).unwrap();
    let probe = verified_video.pts.clone();
    let timestamps = probe;
    assert_eq!(timestamps.len(), 8);
    for (frame, time) in timestamps.iter().enumerate() {
        assert!((time - frame as f64 * 1001.0 / 30000.0).abs() < 0.000_001);
    }
    let decoded = verified_video.samples;
    let samples = &decoded;
    let tick = |n: u64| n * 48000 * 1001 / 30000;
    assert_eq!(samples.len() as u64, tick(8));
    let overlap_start = tick(2);
    let overlap_end = tick(6);
    let a_start = tick(1);
    let b_start = tick(2);
    for (n, actual) in samples.iter().enumerate() {
        let n = n as u64;
        let alpha = if n < overlap_start {
            0.0
        } else if n >= overlap_end {
            1.0
        } else {
            (n - overlap_start) as f64 / (overlap_end - overlap_start) as f64
        };
        let a = if n < overlap_end {
            f64::from(value_a(a_start + n))
        } else {
            0.0
        };
        let b = if n >= overlap_start {
            f64::from(value_b(b_start + n - overlap_start))
        } else {
            0.0
        };
        let expected = ((a * (1.0 - alpha) + b * alpha) * 32767.0 / 32768.0).round() as i16;
        assert!(
            actual.abs_diff(expected) <= 1,
            "sample {n}: actual {actual} expected {expected}"
        );
    }
    // Visual easing must not alter the independently timed audio crossfade.
    let mut eased_doc: serde_json::Value =
        serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    eased_doc["version"] = json!(2);
    for shader in ["chromatic-split", "whip-pan", "cinematic-zoom"] {
        eased_doc["shader"] = json!(shader);
        fs::write(&manifest, serde_json::to_vec(&eased_doc).unwrap()).unwrap();
        let eased_video = root.join(format!("{shader}.mp4"));
        let result = Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("transition-render")
            .args(["--video-codec", "av1"])
            .arg(&manifest)
            .args([
                "--output",
                eased_video.to_str().unwrap(),
                "--backend",
                backend,
            ])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        // Decode actual output in-process, retaining every timestamp.
        let verified_eased_video = rve_media_oracle::Media::read(&eased_video).unwrap();
        let eased_audio = verified_eased_video.samples;
        assert_eq!(eased_audio, decoded);
    }
    // Fractional boundaries can leave one unmatched final sample; a silent scene contributes zero.
    let mut silent = scene("a.wav");
    silent.as_object_mut().unwrap().remove("audio");
    fs::write(root.join("a.json"), serde_json::to_vec(&silent).unwrap()).unwrap();
    fs::write(
        &manifest,
        serde_json::to_vec(&json!({"version":1,
        "from":{"scene":"a.json","start_frame":0,"duration_frames":3},
        "to":{"scene":"b.json","start_frame":0,"duration_frames":3},"transition_frames":1}))
        .unwrap(),
    )
    .unwrap();
    let edge_video = root.join("edge.mp4");
    let edge = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("transition-render")
        .args(["--video-codec", "av1"])
        .arg(&manifest)
        .args([
            "--output",
            edge_video.to_str().unwrap(),
            "--backend",
            backend,
        ])
        .output()
        .unwrap();
    assert!(
        edge.status.success(),
        "{}",
        String::from_utf8_lossy(&edge.stderr)
    );
    // Decode actual output in-process, retaining every timestamp.
    let verified_edge_video = rve_media_oracle::Media::read(&edge_video).unwrap();
    let decoded = verified_edge_video.samples;
    let edge_samples = decoded;
    assert_eq!(edge_samples.len() as u64, tick(5));
    assert!(
        edge_samples[..tick(2) as usize]
            .iter()
            .all(|sample| *sample == 0)
    );
    assert_eq!(*edge_samples.last().unwrap(), 0);
    assert_ne!(edge_samples[edge_samples.len() - 2], 0);

    // Different source formats must fail explicitly instead of silently resampling or dropping audio.
    fs::write(
        root.join("a.json"),
        serde_json::to_vec(&scene("a.wav")).unwrap(),
    )
    .unwrap();
    let mut incompatible = scene("b.wav");
    incompatible["audio"]["sample_rate"] = json!(44100);
    fs::write(
        root.join("b.json"),
        serde_json::to_vec(&incompatible).unwrap(),
    )
    .unwrap();
    let rejected = root.join("rejected.mp4");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("transition-render")
        .args(["--video-codec", "av1"])
        .arg(&manifest)
        .args(["--output", rejected.to_str().unwrap(), "--backend", "cpu"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("matching sample rates and channels"));
    assert!(!rejected.exists());
}
