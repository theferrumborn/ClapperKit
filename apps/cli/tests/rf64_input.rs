//! CLI opt-in exercises captured RF64 input through a real video and WAV bundle.
use rve_audio::{AudioLimits, AudioSource, WavSource};
use std::{
    fs,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn explicit_rf64_input_budget_controls_real_render() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!("cli-rf64-{}-{nonce}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let samples = 100u64;
    let data_bytes = samples * 2;
    let mut wav = Vec::new();
    // Construct a small RF64 payload so the same parser runs without a multi-gigabyte fixture.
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
    fs::write(root.join("input.wav"), &wav).unwrap();
    let scene = serde_json::json!({"schema_version":3,"name":"rf64 input","width":16,"height":16,
        "fps":{"numerator":10,"denominator":1},"duration_frames":1,"background":[0,0,0,1],"fonts":[],"layers":[],
        "audio":{"sample_rate":1000,"channels":1,"assets":[{"id":"voice","path":"input.wav"}],
        "tracks":[{"id":"voice","asset":"voice","start_frame":0,"end_frame":1,"channel_map":[[1]]}],"word_cues":[]}});
    let scene_path = root.join("scene.json");
    fs::write(&scene_path, serde_json::to_vec(&scene).unwrap()).unwrap();
    let run = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("render")
            .arg(&scene_path)
            .arg("--output")
            .arg(root.join("out.mp4"))
            .arg("--audio-output")
            .arg(root.join("out.wav"))
            .arg("--sync-manifest")
            .arg(root.join("sync.json"))
            .arg("--no-frame-cache")
            .args(extra)
            .output()
            .unwrap()
    };
    assert!(!run(&[]).status.success());
    assert!(
        !run(&["--rf64-input-max-bytes", &(wav.len() - 1).to_string()])
            .status
            .success()
    );
    // Each copy fits separately, but two captures exceed the aggregate limit.
    let mut two = scene.clone();
    two["audio"]["assets"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"id":"extra","path":"input.wav"}));
    fs::write(&scene_path, serde_json::to_vec(&two).unwrap()).unwrap();
    let allowed = 2 * wav.len() - 1;
    let aggregate = run(&["--rf64-input-max-bytes", &allowed.to_string()]);
    assert!(!aggregate.status.success());
    assert!(String::from_utf8_lossy(&aggregate.stderr).contains("aggregate snapshot"));
    fs::write(&scene_path, serde_json::to_vec(&scene).unwrap()).unwrap();
    let mut damaged = wav.clone();
    damaged[28..36].copy_from_slice(&u64::MAX.to_le_bytes());
    fs::write(root.join("input.wav"), &damaged).unwrap();
    assert!(
        !run(&["--rf64-input-max-bytes", &allowed.to_string()])
            .status
            .success()
    );
    assert!(!root.join("out.mp4").exists() && !root.join("out.wav").exists());
    fs::write(root.join("input.wav"), &wav).unwrap();
    let result = run(&["--rf64-input-max-bytes", &allowed.to_string()]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let mut audio = WavSource::new(
        fs::File::open(root.join("out.wav")).unwrap(),
        &AudioLimits::default(),
    )
    .unwrap();
    let block = audio.read_block(128).unwrap().unwrap();
    // PCM16 re-quantization maps the input 0.5 to its expected nearest output code.
    assert_eq!(block.samples.len(), 100);
    assert!(
        block
            .samples
            .iter()
            .all(|sample| (*sample - 0.5).abs() < 1.0 / 32768.0)
    );
    assert!(root.join("out.mp4").is_file() && root.join("sync.json").is_file());
    fs::remove_dir_all(root).unwrap();
}
