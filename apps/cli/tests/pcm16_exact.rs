//! Real CLI bundles retain legacy PCM bytes unless exact code mapping is selected.
use rve_audio::{AudioLimits, AudioSource, WavSource};
use std::{
    fs,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn pcm16_exact_is_opt_in_and_manifest_binds_the_actual_wav() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!("cli-pcm16-{}-{nonce}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let pattern: [i16; 10] = [
        i16::MIN,
        -32767,
        -20000,
        -16385,
        -1,
        0,
        1,
        16385,
        20000,
        i16::MAX,
    ];
    let codes: Vec<i16> = (0..100).map(|i| pattern[i % pattern.len()]).collect();
    let mut wav = Vec::new();
    // A minimal RIFF input carries exact integer codes and matches the 100-frame scene clock.
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&236u32.to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1000u32.to_le_bytes());
    wav.extend_from_slice(&2000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&200u32.to_le_bytes());
    for code in &codes {
        wav.extend_from_slice(&code.to_le_bytes());
    }
    fs::write(root.join("input.wav"), wav).unwrap();
    let scene = serde_json::json!({"schema_version":3,"name":"pcm16 codes","width":16,"height":16,"fps":{"numerator":10,"denominator":1},"duration_frames":1,"background":[0,0,0,1],"fonts":[],"layers":[],"audio":{"sample_rate":1000,"channels":1,"assets":[{"id":"voice","path":"input.wav"}],"tracks":[{"id":"voice","asset":"voice","start_frame":0,"end_frame":1,"channel_map":[[1]]}],"word_cues":[]}});
    let scene_path = root.join("scene.json");
    fs::write(&scene_path, serde_json::to_vec(&scene).unwrap()).unwrap();
    for exact in [false, true] {
        let stem = if exact { "exact" } else { "legacy" };
        let movie = root.join(format!("{stem}.mp4"));
        let output = root.join(format!("{stem}.wav"));
        let manifest = root.join(format!("{stem}.json"));
        let mut command = Command::new(env!("CARGO_BIN_EXE_rve"));
        command
            .arg("render")
            .arg(&scene_path)
            .arg("--output")
            .arg(&movie)
            .arg("--audio-output")
            .arg(&output)
            .arg("--sync-manifest")
            .arg(&manifest)
            .arg("--no-frame-cache");
        if exact {
            command.arg("--pcm16-exact");
        }
        let result = command.output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let response: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        if exact {
            assert_eq!(response["pcm16_quantization"], "exact-codes-v1");
        } else {
            assert!(response.get("pcm16_quantization").is_none());
        }
        let bytes = fs::read(&output).unwrap();
        let mut source =
            WavSource::new(std::io::Cursor::new(bytes.clone()), &AudioLimits::default()).unwrap();
        let actual = source.read_block(100).unwrap().unwrap().samples;
        let expected: Vec<f32> = codes
            .iter()
            .map(|&code| {
                if exact {
                    f32::from(code) / 32768.0
                } else {
                    let sample = f32::from(code) / 32768.0;
                    let value = if sample <= -1.0 {
                        i16::MIN
                    } else {
                        (sample * 32767.0).round() as i16
                    };
                    f32::from(value) / 32768.0
                }
            })
            .collect();
        assert_eq!(actual, expected);
        let doc: serde_json::Value = serde_json::from_slice(&fs::read(manifest).unwrap()).unwrap();
        assert_eq!(
            doc["audio"]["blake3"],
            blake3::hash(&bytes).to_hex().as_str()
        );
        if exact {
            assert_eq!(doc["audio"]["pcm16_quantization"], "exact-codes-v1");
        } else {
            assert!(doc["audio"].get("pcm16_quantization").is_none());
        }
    }
    let invalid = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("render")
        .arg(&scene_path)
        .arg("--output")
        .arg(root.join("missing-parent/out.mp4"))
        .arg("--pcm16-exact")
        .output()
        .unwrap();
    assert!(!invalid.status.success());
    assert!(!root.join("missing-parent").exists());
    fs::remove_dir_all(root).unwrap();
}
