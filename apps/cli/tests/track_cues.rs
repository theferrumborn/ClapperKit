//! Exercise source cues through the real CLI and admitted track clock.
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn track_cues_follow_trim_loop_and_existing_indices_without_clobber() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "track-cues-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir_all(&root).unwrap();
    // A valid silent source admits the same sample clock used by playback.
    let samples = 4800u32;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + samples * 2).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&48_000u32.to_le_bytes());
    wav.extend_from_slice(&96_000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(samples * 2).to_le_bytes());
    wav.resize(wav.len() + samples as usize * 2, 0);
    fs::write(root.join("source.wav"), wav).unwrap();
    let scene = json!({"schema_version":8,"name":"track cues","width":64,"height":64,
        "fps":{"numerator":30,"denominator":1},"duration_frames":4,
        "background":[0,0,0,1],"fonts":[],"layers":[],
        "audio":{"sample_rate":48000,"channels":1,"assets":[{"id":"a","path":"source.wav"}],
          "tracks":[{"id":"voice","asset":"a","start_frame":1,"end_frame":3,"source_start_sample":800,"source_end_sample":2400,"loop":true,"channel_map":[[1]]}],
          "word_cues":[{"text":"existing","start_sample":100,"end_sample":200}]}});
    let source = root.join("scene.json");
    let script = root.join("cues.json");
    let output = root.join("out.json");
    fs::write(&source, serde_json::to_vec(&scene).unwrap()).unwrap();
    fs::write(&script, serde_json::to_vec(&json!({"version":1,"track":"voice","cues":[{"text":"hello","start_sample":1000,"end_sample":1200}]})).unwrap()).unwrap();
    let run = |scene: &std::path::Path, output: &std::path::Path| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .args([
                "apply-track-cues",
                scene.to_str().unwrap(),
                "--script",
                script.to_str().unwrap(),
                "--output",
                output.to_str().unwrap(),
            ])
            .output()
            .unwrap()
    };
    let first = run(&source, &output);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let bytes = fs::read(&output).unwrap();
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        result["audio"]["word_cues"],
        json!([
        {"text":"existing","start_sample":100,"end_sample":200},
        {"text":"hello","start_sample":1800,"end_sample":2000},
        {"text":"hello","start_sample":3400,"end_sample":3600}])
    );
    assert!(!run(&source, &output).status.success());
    assert_eq!(fs::read(&output).unwrap(), bytes);
    // Inserting ahead of existing cues could invalidate bindings, so reject it.
    let mut conflict = scene;
    conflict["audio"]["word_cues"][0]["start_sample"] = json!(1900);
    conflict["audio"]["word_cues"][0]["end_sample"] = json!(2100);
    let bad = root.join("bad.json");
    let absent = root.join("absent.json");
    fs::write(&bad, serde_json::to_vec(&conflict).unwrap()).unwrap();
    assert!(!run(&bad, &absent).status.success());
    assert!(!absent.exists());
    // Unknown track IDs cannot publish an apparently successful empty result.
    fs::write(
        &script,
        serde_json::to_vec(&json!({"version":1,"track":"missing","cues":[
            {"text":"hello","start_sample":1000,"end_sample":1200}
        ]}))
        .unwrap(),
    )
    .unwrap();
    assert!(!run(&source, &absent).status.success());
    assert!(!absent.exists());
    // Invalid source intervals and cues outside the trimmed track must not publish a scene.
    for (start, end) in [(1200, 1000), (2500, 2600)] {
        fs::write(
            &script,
            serde_json::to_vec(&json!({"version":1,"track":"voice","cues":[
                {"text":"hello","start_sample":start,"end_sample":end}
            ]}))
            .unwrap(),
        )
        .unwrap();
        assert!(!run(&source, &absent).status.success());
        assert!(!absent.exists());
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn projected_source_cue_drives_karaoke_and_rig_at_fractional_frame_boundary() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "track-cue-chain-{}-{}",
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
    // The pulse begins one sample after the first fractional-rate frame boundary.
    let samples = 16_016u32;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + samples * 2).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&48_000u32.to_le_bytes());
    wav.extend_from_slice(&96_000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(samples * 2).to_le_bytes());
    for i in 0..samples {
        wav.extend_from_slice(
            &(if (1602..4805).contains(&i) {
                16384i16
            } else {
                0
            })
            .to_le_bytes(),
        );
    }
    fs::write(root.join("source.wav"), wav).unwrap();
    let scene = json!({"schema_version":8,"name":"cue chain","width":160,"height":64,
        "fps":{"numerator":30000,"denominator":1001},"duration_frames":10,
        "background":[0,0,0,1],"fonts":[{"id":"body","path":"font.ttf","family":"Noto Sans"}],
        "audio":{"sample_rate":48000,"channels":1,"assets":[{"id":"a","path":"source.wav"}],
          "tracks":[{"id":"voice","asset":"a","start_frame":0,"end_frame":10,"channel_map":[[1]]}],
          "word_cues":[{"text":"old","start_sample":100,"end_sample":200}]},
        "rig":{"bones":[{"id":"root"}],"poses":[{"id":"idle","bones":[]},
          {"id":"move","bones":[{"bone":"root","delta":{"x":20}}]}],"expressions":[],
          "playback":{"poses":[{"frame":0,"value":"idle","easing":{"type":"step"}}],"expressions":[]}},
        "layers":[{"id":"actor","content":{"type":"rect","width":8,"height":8},
          "transform":{"x":4,"y":8},"color":[1,0,0,1],"rig_attachment":{"bone":"root"}},
          {"id":"lyric","color":[1,1,1,1],"content":{"type":"text","text":"old","font":"body","size":24,"max_width":150},"transform":{"x":50,"y":8}}]});
    fs::write(root.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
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
        "apply-track-cues",
        "scene.json",
        json!({"version":1,"track":"voice",
        "cues":[{"text":"go","start_sample":1602,"end_sample":4805}]}),
        "mapped.json",
    );
    invoke(
        "apply-karaoke-cues",
        "mapped.json",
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
    assert_eq!(receipt["placements"][0]["sample"], 1602);
    assert_eq!(receipt["placements"][0]["frame"], 2);
    let project = rve_project::Project::open(&root.join("final.json")).unwrap();
    let mut source = project
        .audio_inputs
        .timeline_source(&project.scene)
        .unwrap();
    let mut pcm = Vec::new();
    while let Some(block) = rve_audio::AudioSource::read_block(&mut source, 8192).unwrap() {
        pcm.extend(block.samples);
    }
    assert_eq!(pcm[1601], 0.0);
    assert_eq!(pcm[1602], 0.5);
    let mut renderer = rve_render::Renderer::new_with_inputs(
        &project.scene,
        project.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap();
    let before = renderer.render(&project.scene, 1).unwrap();
    let after = renderer.render(&project.scene, 2).unwrap();
    let pixel = |frame: &rve_render::Frame, x: usize, y: usize| -> [u8; 4] {
        frame.rgba[(y * 160 + x) * 4..(y * 160 + x) * 4 + 4]
            .try_into()
            .unwrap()
    };
    assert_eq!(pixel(&before, 6, 10), [255, 0, 0, 255]);
    assert_eq!(pixel(&after, 26, 10), [255, 0, 0, 255]);
    // Examine the text region alone so actor motion cannot satisfy this check.
    assert!((0..64).any(|y| (50..160).any(|x| pixel(&before, x, y) != pixel(&after, x, y))));
    fs::remove_dir_all(root).unwrap();
}
