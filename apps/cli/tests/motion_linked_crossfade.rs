//! Exercise linked scene crossfades against independent sample-by-sample gains.
#![cfg(feature = "clip-decode")]
use rve_audio::AudioSource;
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn partial_clip_crossfade_uses_global_overlap_and_keeps_existing_fades() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = base
        .join(".tmp")
        .join(format!("motion-crossfade-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::copy(
        base.join("fixtures/skill-audio-current-v1/project-sync/video.mp4"),
        root.join("clip.mp4"),
    )
    .unwrap();
    fs::copy(
        base.join("examples/collage-cutout/assets/fonts/NotoSans-Regular.ttf"),
        root.join("font.ttf"),
    )
    .unwrap();
    // Mono 48-kHz PCM16, exactly 0.5 amplitude for two seconds.
    let frames = 96_000u32;
    let mut wave = Vec::new();
    wave.extend_from_slice(b"RIFF");
    wave.extend_from_slice(&(36 + frames * 2).to_le_bytes());
    wave.extend_from_slice(b"WAVEfmt ");
    wave.extend_from_slice(&16u32.to_le_bytes());
    wave.extend_from_slice(&1u16.to_le_bytes());
    wave.extend_from_slice(&1u16.to_le_bytes());
    wave.extend_from_slice(&48_000u32.to_le_bytes());
    wave.extend_from_slice(&96_000u32.to_le_bytes());
    wave.extend_from_slice(&2u16.to_le_bytes());
    wave.extend_from_slice(&16u16.to_le_bytes());
    wave.extend_from_slice(b"data");
    wave.extend_from_slice(&(frames * 2).to_le_bytes());
    for _ in 0..frames {
        wave.extend_from_slice(&16384i16.to_le_bytes());
    }
    fs::write(root.join("tone.wav"), wave).unwrap();
    let clip = |id: &str, start, end| {
        json!({"id":id,"kind":"video_clip","asset":"v","x":0,"y":0,
        "width":320,"height":180,"start_frame":start,"end_frame":end,
        "clip":{"source_fps":{"numerator":30000,"denominator":1001},"source_start_frame":0,"source_frames":40}})
    };
    let input = json!({"format_version":1,"name":"crossfade","width":320,"height":180,
        "fps":{"numerator":30,"denominator":1},"background":"#000000",
        "theme":{"text":"#ffffff","accent":"#ffffff","muted":"#ffffff"},"font":{"path":"font.ttf","family":"Noto Sans"},
        "assets":[{"id":"v","kind":"clip","path":"clip.mp4"}],
        "audio_timeline":{"sample_rate":48000,"channels":1,"assets":[{"id":"a","path":"tone.wav"}],"tracks":[]},
        "linked_audio_tracks":[
            {"clip":"out","id":"out-audio","asset":"a","source_start_sample":0,"scene_crossfade":true,"channel_map":[[1]]},
            {"clip":"in","id":"in-audio","asset":"a","source_start_sample":0,"scene_crossfade":true,"fade_in_samples":1600,"channel_map":[[1]]}],
        "scenes":[{"id":"one","duration_frames":30,"elements":[clip("out",0,30)]},
                  {"id":"two","duration_frames":30,"transition_frames":12,"elements":[clip("in",4,20)]}]});
    let source = root.join("motion.json");
    let output = root.join("scene.json");
    fs::write(&source, serde_json::to_vec(&input).unwrap()).unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "motion",
            "compile",
            source.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let document: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
    assert_eq!(document["schema_version"], rve_scene::SCHEMA_VERSION);
    let project = rve_project::Project::open(&output).unwrap();
    let mut audio = project
        .audio_inputs
        .timeline_source(&project.scene)
        .unwrap();
    let mut samples = Vec::new();
    while let Some(block) = audio.read_block(733).unwrap() {
        samples.extend(block.samples);
    }
    assert_eq!(samples.len(), 48 * 1600);
    for (n, sample) in samples.iter().enumerate() {
        // Both scene transitions occupy frames [18,30); the incoming clip starts at frame 22.
        let out = if n < 48000 {
            (48000usize.saturating_sub(n).min(19200)) as f64 / 19200.0
        } else {
            0.0
        };
        let incoming = if (35200..60800).contains(&n) {
            let cross = n.saturating_sub(28800).min(19200) as f64 / 19200.0;
            let local = (n - 35200).min(1600) as f64 / 1600.0;
            cross * local
        } else {
            0.0
        };
        let expected = 0.5 * (out + incoming);
        assert!((f64::from(*sample) - expected).abs() < 1e-6, "sample {n}");
    }
}

#[test]
fn linked_shader_timeline_keeps_absolute_and_nested_clocks() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = base.join(".tmp").join(format!(
        "linked-shader-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&root).unwrap();
    fs::copy(
        base.join("fixtures/skill-audio-current-v1/project-sync/video.mp4"),
        root.join("clip.mp4"),
    )
    .unwrap();
    fs::copy(
        base.join("examples/collage-cutout/assets/fonts/NotoSans-Regular.ttf"),
        root.join("font.ttf"),
    )
    .unwrap();
    let frames = 96_000_u32;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + frames * 2).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&48000_u32.to_le_bytes());
    wav.extend_from_slice(&96000_u32.to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(frames * 2).to_le_bytes());
    for _ in 0..frames {
        wav.extend_from_slice(&16384_i16.to_le_bytes());
    }
    fs::write(root.join("tone.wav"), &wav).unwrap();
    let clip = |id: &str, start: u32, end: u32| {
        json!({"id":id,"kind":"video_clip","asset":"v","x":0,"y":0,"width":320,"height":180,
        "start_frame":start,"end_frame":end,"clip":{"source_fps":{"numerator":30000,"denominator":1001},"source_start_frame":0,"source_frames":40}})
    };
    let recipe = json!({"format_version":1,"name":"linked shader","width":320,"height":180,
      "fps":{"numerator":30000,"denominator":1001},"background":"#000000",
      "theme":{"text":"#ffffff","accent":"#ffffff","muted":"#ffffff"},"font":{"path":"font.ttf","family":"Noto Sans"},
      "assets":[{"id":"v","kind":"clip","path":"clip.mp4"}],
      "audio_timeline":{"sample_rate":48000,"channels":1,"assets":[{"id":"a","path":"tone.wav"}],"tracks":[]},
      "linked_audio_tracks":[
        {"clip":"out","id":"out-audio","asset":"a","source_start_sample":0,"scene_crossfade":true,"channel_map":[[1]]},
        {"clip":"in","id":"in-audio","asset":"a","source_start_sample":0,"scene_crossfade":true,"fade_in_samples":1600,"channel_map":[[1]]}],
      "scenes":[{"id":"one","duration_frames":30,"elements":[clip("out",0,30)]},
        {"id":"two","duration_frames":30,"transition":{"kind":"whip-pan","frames":12,"ease":"none"},"elements":[clip("in",4,20)]}]});
    let source = root.join("motion.json");
    let timeline = root.join("timeline.json");
    fs::write(&source, serde_json::to_vec(&recipe).unwrap()).unwrap();
    let compile = |input: &Path, output: &Path| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(["motion", "compile-timeline"])
            .arg(input)
            .arg("--output")
            .arg(output)
            .output()
            .unwrap()
    };
    let result = compile(&source, &timeline);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let manifest: Value = serde_json::from_slice(&fs::read(&timeline).unwrap()).unwrap();
    let audio: Value = serde_json::from_slice(
        &fs::read(root.join(manifest["audio_scene"].as_str().unwrap())).unwrap(),
    )
    .unwrap();
    assert_eq!(audio["schema_version"], rve_scene::SCHEMA_VERSION);
    assert_eq!(audio["audio"]["tracks"][0]["start_frame"], 0);
    assert_eq!(audio["audio"]["tracks"][1]["start_frame"], 22);
    assert_eq!(audio["audio"]["tracks"][1]["end_frame"], 38);
    let mut with_bed = recipe.clone();
    with_bed["audio_timeline"]["tracks"] = json!([{"id":"bed","asset":"a","start_frame":0,"end_frame":10,"gain":0.0,"channel_map":[[1]]}]);
    let bed_source = root.join("bed.json");
    let bed_timeline = root.join("bed-timeline.json");
    fs::write(&bed_source, serde_json::to_vec(&with_bed).unwrap()).unwrap();
    let result = compile(&bed_source, &bed_timeline);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let bed: Value = serde_json::from_slice(&fs::read(&bed_timeline).unwrap()).unwrap();
    let bed_audio: Value =
        serde_json::from_slice(&fs::read(root.join(bed["audio_scene"].as_str().unwrap())).unwrap())
            .unwrap();
    assert_eq!(bed_audio["audio"]["tracks"].as_array().unwrap().len(), 3);
    assert_eq!(bed_audio["audio"]["tracks"][0]["id"], "bed");
    let mut nested = recipe.clone();
    let mut ramp = wav[..44].to_vec();
    for n in 0..frames {
        ramp.extend_from_slice(&(1000_i16 + (n / 4) as i16).to_le_bytes());
    }
    fs::write(root.join("ramp.wav"), ramp).unwrap();
    nested["audio_timeline"]["assets"][0]["path"] = json!("ramp.wav");
    nested["components"] = json!([{"id":"group","width":320,"height":180,"duration_frames":24,
      "elements":[{"id":"inside","kind":"video_clip","asset":"v","x":0,"y":0,"width":320,"height":180,"start_frame":4,"end_frame":15,
      "clip":{"source_fps":{"numerator":30000,"denominator":1001},"source_start_frame":0,"source_frames":40,"playback_rate":{"numerator":2,"denominator":1}}}]}]);
    nested["scenes"][0]["elements"].as_array_mut().unwrap().push(json!({"id":"instance","kind":"component","component":"group","x":0,"y":0,"start_frame":5,"end_frame":25,"playback_start_frame":2}));
    nested["linked_audio_tracks"] = json!([{"clip":"inside","instance_path":["instance"],"id":"nested","asset":"a","source_start_sample":53,"channel_map":[[1]]}]);
    let nested_source = root.join("nested.json");
    let nested_timeline = root.join("nested-timeline.json");
    fs::write(&nested_source, serde_json::to_vec(&nested).unwrap()).unwrap();
    let result = compile(&nested_source, &nested_timeline);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let doc: Value = serde_json::from_slice(&fs::read(&nested_timeline).unwrap()).unwrap();
    let audio: Value =
        serde_json::from_slice(&fs::read(root.join(doc["audio_scene"].as_str().unwrap())).unwrap())
            .unwrap();
    let track = &audio["audio"]["tracks"][0];
    assert_eq!(
        (track["start_frame"].as_u64(), track["end_frame"].as_u64()),
        (Some(7), Some(18))
    );
    assert_eq!(
        track["playback_rate"],
        json!({"numerator":2,"denominator":1})
    );
    let mut ambiguous = recipe.clone();
    ambiguous["scenes"][1]["elements"]
        .as_array_mut()
        .unwrap()
        .push(clip("out", 0, 8));
    let bad = root.join("ambiguous.json");
    let bad_out = root.join("ambiguous-timeline.json");
    fs::write(&bad, serde_json::to_vec(&ambiguous).unwrap()).unwrap();
    let result = compile(&bad, &bad_out);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("ambiguous"));
    assert!(!bad_out.exists());
    let mut oversized = recipe.clone();
    let link = oversized["linked_audio_tracks"][0].clone();
    oversized["linked_audio_tracks"] = json!(vec![link.clone(); 65]);
    // Invalid scene data proves that the budget is rejected before any scene compilation.
    oversized["scenes"][0]["elements"][0]["kind"] = json!("invalid-kind");
    let oversized_path = root.join("oversized.json");
    let oversized_out = root.join("oversized-timeline.json");
    fs::write(&oversized_path, serde_json::to_vec(&oversized).unwrap()).unwrap();
    let result = compile(&oversized_path, &oversized_out);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("track budget"));
    assert!(!oversized_out.exists());
    oversized["linked_audio_tracks"] = json!([link]);
    oversized["audio_timeline"]["tracks"] = json!(vec![
        json!({"id":"bed","asset":"a",
        "start_frame":0,"end_frame":1,"channel_map":[[1]]});
        64
    ]);
    fs::write(&oversized_path, serde_json::to_vec(&oversized).unwrap()).unwrap();
    let result = compile(&oversized_path, &oversized_out);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("track budget"));
    assert!(!oversized_out.exists());
    if std::env::var_os("RVE_VERIFY_LINKED_SHADER").is_none() {
        return;
    }
    let video = root.join("output.mp4");
    let backend = if std::env::var_os("RVE_VERIFY_TRANSITION_GPU").is_some() {
        "gpu"
    } else {
        "cpu"
    };
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("transition-render")
        .args(["--video-codec", "av1"])
        .arg(&timeline)
        .args(["--backend", backend, "--output"])
        .arg(&video)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    // Decode actual output in-process, retaining every timestamp.
    let verified_video = rve_media_oracle::Media::read(&video).unwrap();
    let decoded = verified_video.samples;
    let samples = decoded;
    let tick = |f: u64| f * 48000 * 1001 / 30000;
    assert_eq!(samples.len() as u64, tick(48));
    for (n, actual) in samples.iter().enumerate() {
        let n = n as u64;
        let out = if n < tick(30) {
            (tick(30) - n).min(tick(30) - tick(18)) as f64 / (tick(30) - tick(18)) as f64
        } else {
            0.0
        };
        let incoming = if n >= tick(22) && n < tick(38) {
            (n - tick(18)).min(tick(30) - tick(18)) as f64 / (tick(30) - tick(18)) as f64
                * (n - tick(22)).min(1600) as f64
                / 1600.0
        } else {
            0.0
        };
        let expected = ((out + incoming) * 0.5 * 32767.0).round() as i16;
        assert!(
            actual.abs_diff(expected) <= 2,
            "sample {n}: {actual} vs {expected}"
        );
    }
    let nested_video = root.join("nested-output.mp4");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("transition-render")
        .args(["--video-codec", "av1"])
        .arg(&nested_timeline)
        .args(["--backend", backend, "--output"])
        .arg(&nested_video)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    // Decode actual output in-process, retaining every timestamp.
    let verified_nested_video = rve_media_oracle::Media::read(&nested_video).unwrap();
    let decoded = verified_nested_video.samples;
    let nested_samples = decoded;
    assert_eq!(nested_samples.len() as u64, tick(48));
    assert_eq!(nested_samples[tick(6) as usize], 0);
    assert_eq!(nested_samples[tick(19) as usize], 0);
    // A slowly varying ramp exposes both the source trim and the nested 2x clock.
    for frame in [8, 12, 17] {
        let n = tick(frame);
        let source = 53 + 2 * (n - tick(7));
        let expected = ((1000 + source / 4) as f64 * 32767.0 / 32768.0).round() as i16;
        assert!(
            nested_samples[n as usize].abs_diff(expected) <= 8,
            "nested frame {frame}"
        );
    }
}
