//! Real CLI publication preserves indices, sample boundaries and no-clobber.
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn srt_import_publishes_exact_cues_and_rejects_conflicts() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "srt-cues-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir_all(&root).unwrap();
    // A real PCM pulse independently anchors the authored 1–3 ms interval.
    let samples = 88_200u32;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + samples * 2).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&44_100u32.to_le_bytes());
    wav.extend_from_slice(&88_200u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(samples * 2).to_le_bytes());
    for index in 0..samples {
        wav.extend_from_slice(
            &(if (45..133).contains(&index) {
                16384i16
            } else {
                0
            })
            .to_le_bytes(),
        );
    }
    fs::write(root.join("pulse.wav"), wav).unwrap();
    let scene = json!({"schema_version":8,"name":"SRT", "width":64,"height":64,
        "fps":{"numerator":30,"denominator":1},"duration_frames":60,
        "background":[0,0,0,1],"fonts":[],"layers":[],
        "audio":{"sample_rate":44100,"channels":1,"assets":[{"id":"sound","path":"pulse.wav"}],
          "tracks":[{"id":"pulse","asset":"sound","start_frame":0,"end_frame":60,"channel_map":[[1]]}],
          "word_cues":[{"text":"prior","start_sample":0,"end_sample":10}]}});
    fs::write(root.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
    let source_bytes = fs::read(root.join("scene.json")).unwrap();
    fs::write(root.join("captions.srt"), "1\n00:00:00,001 --> 00:00:00,003\nMerhaba\n世界\n\n2\n00:00:00,003 --> 00:00:00,010\nمرحبا\n").unwrap();
    let invoke = |source: &str, output: &str| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .args([
                "apply-subtitle-cues",
                root.join(source).to_str().unwrap(),
                "--srt",
                root.join("captions.srt").to_str().unwrap(),
                "--output",
                root.join(output).to_str().unwrap(),
            ])
            .output()
            .unwrap()
    };
    let result = invoke("scene.json", "out.json");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let bytes = fs::read(root.join("out.json")).unwrap();
    let output: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        output["audio"]["word_cues"],
        json!([
        {"text":"prior","start_sample":0,"end_sample":10},
        {"text":"Merhaba\n世界","start_sample":45,"end_sample":133},
        {"text":"مرحبا","start_sample":133,"end_sample":441}])
    );
    let project = rve_project::Project::open(&root.join("out.json")).unwrap();
    let mut source = project
        .audio_inputs
        .timeline_source(&project.scene)
        .unwrap();
    let mut pcm = Vec::new();
    while let Some(block) = rve_audio::AudioSource::read_block(&mut source, 1024).unwrap() {
        pcm.extend(block.samples);
    }
    assert_eq!([pcm[44], pcm[45], pcm[132], pcm[133]], [0.0, 0.5, 0.5, 0.0]);
    assert!(!invoke("scene.json", "out.json").status.success());
    assert_eq!(fs::read(root.join("out.json")).unwrap(), bytes);
    // Offsets move the rounded sample boundaries exactly and preserve existing cue indices.
    let shifted = |offset: &str, output: &str| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("apply-subtitle-cues")
            .arg(root.join("scene.json"))
            .arg("--srt")
            .arg(root.join("captions.srt"))
            .args(["--offset-samples", offset, "--output"])
            .arg(root.join(output))
            .output()
            .unwrap()
    };
    let result = shifted("44", "shifted.json");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let shifted_scene: Value =
        serde_json::from_slice(&fs::read(root.join("shifted.json")).unwrap()).unwrap();
    assert_eq!(
        shifted_scene["audio"]["word_cues"],
        json!([
            {"text":"prior","start_sample":0,"end_sample":10},
            {"text":"Merhaba\n世界","start_sample":89,"end_sample":177},
            {"text":"مرحبا","start_sample":177,"end_sample":485}
        ])
    );
    let result = shifted("-35", "negative.json");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let negative_scene: Value =
        serde_json::from_slice(&fs::read(root.join("negative.json")).unwrap()).unwrap();
    assert_eq!(negative_scene["audio"]["word_cues"][1]["start_sample"], 10);
    for (offset, output) in [
        ("-46", "underflow.json"),
        ("-36", "overlap.json"),
        ("88200", "beyond.json"),
        ("9223372036854775807", "overflow.json"),
    ] {
        assert!(!shifted(offset, output).status.success(), "{offset}");
        assert!(!root.join(output).exists());
    }
    assert_eq!(fs::read(root.join("scene.json")).unwrap(), source_bytes);
    let mut conflict = scene;
    conflict["audio"]["word_cues"][0]["end_sample"] = json!(46);
    fs::write(
        root.join("conflict.json"),
        serde_json::to_vec(&conflict).unwrap(),
    )
    .unwrap();
    assert!(!invoke("conflict.json", "absent.json").status.success());
    assert!(!root.join("absent.json").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn imported_srt_drives_rig_and_karaoke_at_fractional_clock_boundaries() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "srt-chain-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("font.ttf"),
        include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    // 34 ms and 101 ms map to samples 1500 and 4455 by ceiling at 44.1 kHz.
    let samples = 14_715u32;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + samples * 2).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&44_100u32.to_le_bytes());
    wav.extend_from_slice(&88_200u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(samples * 2).to_le_bytes());
    for sample in 0..samples {
        wav.extend_from_slice(
            &(if (1500..4455).contains(&sample) {
                16384i16
            } else {
                0
            })
            .to_le_bytes(),
        );
    }
    fs::write(root.join("pulse.wav"), wav).unwrap();
    let scene = json!({"schema_version":8,"name":"SRT chain","width":160,"height":64,
        "fps":{"numerator":30000,"denominator":1001},"duration_frames":10,
        "background":[0,0,0,1],"fonts":[{"id":"body","path":"font.ttf","family":"Noto Sans"}],
        "audio":{"sample_rate":44100,"channels":1,"assets":[{"id":"a","path":"pulse.wav"}],
          "tracks":[{"id":"voice","asset":"a","start_frame":0,"end_frame":10,"channel_map":[[1]]}],
          "word_cues":[{"text":"old","start_sample":100,"end_sample":200}]},
        "rig":{"bones":[{"id":"root"}],"poses":[{"id":"idle","bones":[]},
          {"id":"move","bones":[{"bone":"root","delta":{"x":20}}]}],"expressions":[],
          "playback":{"poses":[{"frame":0,"value":"idle","easing":{"type":"step"}}],"expressions":[]}},
        "layers":[{"id":"actor","content":{"type":"rect","width":8,"height":8},
          "transform":{"x":4,"y":8},"color":[1,0,0,1],"rig_attachment":{"bone":"root"}},
          {"id":"lyric","color":[1,1,1,1],"content":{"type":"text","text":"old","font":"body","size":24,"max_width":150},"transform":{"x":50,"y":8}}]});
    fs::write(root.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
    fs::write(
        root.join("captions.srt"),
        "1\n00:00:00,034 --> 00:00:00,101\ngo\n",
    )
    .unwrap();
    let imported = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("apply-subtitle-cues")
        .arg(root.join("scene.json"))
        .arg("--srt")
        .arg(root.join("captions.srt"))
        .arg("--output")
        .arg(root.join("imported.json"))
        .output()
        .unwrap();
    assert!(
        imported.status.success(),
        "{}",
        String::from_utf8_lossy(&imported.stderr)
    );
    let invoke = |command: &str, input: &str, script: Value, output: &str| -> Value {
        let path = root.join(format!("{output}.script"));
        fs::write(&path, serde_json::to_vec(&script).unwrap()).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg(command)
            .arg(root.join(input))
            .arg("--script")
            .arg(path)
            .arg("--output")
            .arg(root.join(output))
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice(&result.stdout).unwrap()
    };
    invoke(
        "apply-karaoke-cues",
        "imported.json",
        json!({"version":1,"layer_id":"lyric",
        "first_cue":1,"last_cue":1,"separator":" ","mode":"step",
        "before_color":[0,0,1,1],"active_color":[0,1,0,1],"after_color":[1,1,1,1]}),
        "karaoke.json",
    );
    let receipt = invoke(
        "apply-rig-cues",
        "karaoke.json",
        json!({"version":1,
        "actions":[{"cue_index":1,"boundary":"start","pose":"move"}]}),
        "final.json",
    );
    assert_eq!(receipt["placements"][0]["sample"], 1500);
    assert_eq!(receipt["placements"][0]["frame"], 2);
    let project = rve_project::Project::open(&root.join("final.json")).unwrap();
    let cues = &project.scene.audio.as_ref().unwrap().word_cues;
    assert_eq!(cues[0].text, "old");
    assert_eq!((cues[1].start_sample, cues[1].end_sample), (1500, 4455));
    let mut source = project
        .audio_inputs
        .timeline_source(&project.scene)
        .unwrap();
    let mut pcm = Vec::new();
    while let Some(block) = rve_audio::AudioSource::read_block(&mut source, 1024).unwrap() {
        pcm.extend(block.samples);
    }
    assert_eq!(
        [pcm[1499], pcm[1500], pcm[4454], pcm[4455]],
        [0.0, 0.5, 0.5, 0.0]
    );
    let mut renderer = rve_render::Renderer::new_with_inputs(
        &project.scene,
        project.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap();
    let frames = [1, 2, 3, 4].map(|frame| renderer.render(&project.scene, frame).unwrap());
    let pixel = |frame: &rve_render::Frame, x: usize, y: usize| -> [u8; 4] {
        frame.rgba[(y * 160 + x) * 4..(y * 160 + x) * 4 + 4]
            .try_into()
            .unwrap()
    };
    assert_eq!(pixel(&frames[0], 6, 10), [255, 0, 0, 255]);
    assert_eq!(pixel(&frames[1], 26, 10), [255, 0, 0, 255]);
    // Sample the shaped glyph region independently from the moving actor.
    let has_color = |frame: &rve_render::Frame, channel: usize| {
        (0..64).any(|y| {
            (50..160).any(|x| {
                let p = pixel(frame, x, y);
                p[channel] > 128
                    && (0..3)
                        .filter(|other| *other != channel)
                        .all(|other| p[other] < 16)
            })
        })
    };
    assert!(has_color(&frames[0], 2));
    assert!(has_color(&frames[1], 1) && has_color(&frames[2], 1));
    assert!((0..64).any(|y| (50..160).any(|x| {
        let p = pixel(&frames[3], x, y);
        p[0] > 128 && p[1] > 128 && p[2] > 128
    })));
    fs::remove_dir_all(root).unwrap();
}
