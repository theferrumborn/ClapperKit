//! Explicit tile tuning preserves default output and applies to serial/pipelined CLI bundles.
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

fn render(root: &Path, scene: &Path, stem: &str, flags: &[&str], audio: bool) -> Value {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rve"));
    command
        .arg("render")
        .arg(scene)
        .arg("--output")
        .arg(root.join(format!("{stem}.mp4")))
        .args([
            "--threads",
            "4",
            "--fragment-frames",
            "2",
            "--no-frame-cache",
        ])
        .args(flags);
    if audio {
        command
            .arg("--audio-output")
            .arg(root.join(format!("{stem}.wav")))
            .arg("--sync-manifest")
            .arg(root.join(format!("{stem}.sync.json")));
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn encoder_tile_target_is_opt_in_validated_and_recorded() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!("cli-tiles-{}-{nonce}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let scene = json!({"schema_version":1,"name":"tiles CLI","width":256,"height":256,
        "fps":{"numerator":30,"denominator":1},"duration_frames":6,"background":[0.02,0.03,0.04,1],"fonts":[],
        "layers":[{"id":"moving","content":{"type":"rect","width":64,"height":128},"color":[1,0.2,0.1,1],
            "animations":[{"property":"x","keyframes":[{"frame":0,"value":0,"easing":{"type":"linear"}},
                {"frame":5,"value":192,"easing":{"type":"linear"}}]}]}]});
    let path = root.join("scene.json");
    fs::write(&path, serde_json::to_vec(&scene).unwrap()).unwrap();
    for (stem, flags) in [("legacy", vec![]), ("zero", vec!["--tiles", "0"])] {
        let report = render(&root, &path, stem, &flags, false);
        assert!(report.get("encoder_tuning").is_none());
    }
    assert_eq!(
        fs::read(root.join("legacy.mp4")).unwrap(),
        fs::read(root.join("zero.mp4")).unwrap()
    );
    for target in ["2", "4", "8"] {
        for pipeline in [false, true] {
            let stem = format!("tiles-{target}-{pipeline}");
            let mut flags = vec!["--tiles", target];
            if pipeline {
                flags.push("--pipeline");
            }
            let report = render(&root, &path, &stem, &flags, false);
            assert_eq!(
                report["encoder_tuning"]["requested_tiles"],
                target.parse::<u64>().unwrap()
            );
            assert_eq!(report["stats"]["frames_encoded"], 6);
            assert_eq!(report["stats"]["source"]["rendered_output_frames"], 6);
        }
        assert_eq!(
            fs::read(root.join(format!("tiles-{target}-false.mp4"))).unwrap(),
            fs::read(root.join(format!("tiles-{target}-true.mp4"))).unwrap()
        );
    }
    assert_ne!(
        fs::read(root.join("legacy.mp4")).unwrap(),
        fs::read(root.join("tiles-4-false.mp4")).unwrap()
    );
    for invalid in ["1", "3", "9", "-1", "bad"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("render")
            .arg(&path)
            .arg("--output")
            .arg(root.join("missing-parent/output.mp4"))
            .args(["--tiles", invalid])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(!root.join("missing-parent").exists());
    }
    // Tile selection changes only video encoding; separate WAV output retains identical bytes.
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&436u32.to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1000u32.to_le_bytes());
    wav.extend_from_slice(&2000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&400u32.to_le_bytes());
    for i in 0..200 {
        wav.extend_from_slice(&(if i % 2 == 0 { 10000i16 } else { -10000 }).to_le_bytes());
    }
    fs::write(root.join("input.wav"), wav).unwrap();
    let mut musical = scene;
    musical["schema_version"] = json!(3);
    musical["audio"] = json!({"sample_rate":1000,"channels":1,"assets":[{"id":"voice","path":"input.wav"}],
        "tracks":[{"id":"voice","asset":"voice","start_frame":0,"end_frame":6,"channel_map":[[1]]}],"word_cues":[]});
    let musical_path = root.join("audio.json");
    fs::write(&musical_path, serde_json::to_vec(&musical).unwrap()).unwrap();
    render(&root, &musical_path, "audio-default", &[], true);
    render(
        &root,
        &musical_path,
        "audio-tuned",
        &["--tiles", "4", "--pipeline"],
        true,
    );
    assert_eq!(
        fs::read(root.join("audio-default.wav")).unwrap(),
        fs::read(root.join("audio-tuned.wav")).unwrap()
    );
    let default: Value =
        serde_json::from_slice(&fs::read(root.join("audio-default.sync.json")).unwrap()).unwrap();
    let tuned: Value =
        serde_json::from_slice(&fs::read(root.join("audio-tuned.sync.json")).unwrap()).unwrap();
    assert!(default["settings"].get("requested_tiles").is_none());
    assert_eq!(tuned["settings"]["requested_tiles"], 4);
    if std::env::var_os("RVE_KEEP_TILE_CLI_TEST").is_some() {
        println!("{}", root.display());
    } else {
        fs::remove_dir_all(root).unwrap();
    }
}
