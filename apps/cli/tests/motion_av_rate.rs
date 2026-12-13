//! CLI-authored separate WAV and video clips share a verified rational source clock.
#![cfg(feature = "clip-decode")]
use rve_audio::{AudioSource, WordCue};
use serde_json::json;
use std::{
    fs,
    num::NonZeroU32,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn cli_compiles_video_and_separate_audio_with_matching_speed() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = base
        .join(".tmp")
        .join(format!("motion-av-rate-{}-{nonce}", std::process::id()));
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
    // Construct two seconds of mono PCM16 independently of the production WAV writer.
    let mut wave = Vec::new();
    let frames = 96_000u32;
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
    for n in 0..frames {
        let value =
            (0.5 * (std::f64::consts::TAU * 440.0 * f64::from(n) / 48_000.0).sin() * 32767.0)
                .round() as i16;
        wave.extend_from_slice(&value.to_le_bytes());
    }
    fs::write(root.join("voice.wav"), wave).unwrap();
    let mut motion = json!({"format_version":1,"name":"matching clocks","width":320,"height":180,
        "fps":{"numerator":30,"denominator":1},"background":"#000000",
        "theme":{"text":"#ffffff","accent":"#ffffff","muted":"#ffffff"},
        "font":{"path":"font.ttf","family":"Noto Sans"},
        "assets":[{"id":"clip","kind":"clip","path":"clip.mp4"}],
        "audio_timeline":{"sample_rate":48000,"channels":1,"assets":[{"id":"voice","path":"voice.wav"}],
            "tracks":[{"id":"track","asset":"voice","start_frame":5,"end_frame":25,
                "channel_map":[[1]],"playback_rate":{"numerator":2,"denominator":1}}]},
        "scenes":[{"id":"one","duration_frames":30,"elements":[{"id":"video","kind":"video_clip",
            "asset":"clip","x":0,"y":0,"width":320,"height":180,"start_frame":5,"end_frame":25,
            "clip":{"source_fps":{"numerator":30000,"denominator":1001},"source_start_frame":10,
                "source_frames":40,"playback_rate":{"numerator":2,"denominator":1}}}]}]});
    let input = root.join("motion.json");
    let output = root.join("scene.json");
    fs::write(&input, serde_json::to_vec(&motion).unwrap()).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "motion",
            "compile",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let project = rve_project::Project::open(&output).unwrap();
    assert_eq!(project.scene.schema_version, rve_scene::SCHEMA_VERSION);
    let mut renderer = rve_render::Renderer::new_with_inputs(
        &project.scene,
        project.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap();
    let provider = project.render_inputs.clip_provider("clip").unwrap();
    for (frame, index) in [(5, 10), (6, 11), (7, 13), (15, 29)] {
        let expected = provider
            .frame_at(index * 1001, NonZeroU32::new(30000).unwrap())
            .unwrap()
            .unwrap()
            .identity();
        assert_eq!(
            renderer
                .prepare_frame(&project.scene, frame)
                .unwrap()
                .clip_identities()[0]
                .1,
            expected
        );
    }
    let mut audio = project
        .audio_inputs
        .timeline_source(&project.scene)
        .unwrap();
    // Frame 7 begins at output sample 11200: the 2x clock reaches source sample 6400.
    let cues = audio
        .map_word_cues(
            "track",
            &[WordCue {
                text: "hit".into(),
                start_sample: 6400,
                end_sample: 6402,
            }],
        )
        .unwrap();
    assert_eq!((cues[0].start_sample, cues[0].end_sample), (11200, 11201));
    let mut samples = Vec::new();
    while let Some(block) = audio.read_block(1024).unwrap() {
        samples.extend(block.samples);
    }
    assert_eq!(samples.len(), 48_000);
    assert!(samples[..8000].iter().all(|value| *value == 0.0));
    let mut error = 0.0;
    for n in 1000..25_000 {
        let expected = 0.5 * (std::f64::consts::TAU * 880.0 * n as f64 / 48_000.0).sin();
        error += (f64::from(samples[8000 + n]) - expected).powi(2);
    }
    assert!((error / 24_000.0f64).sqrt() < 0.01);

    // The linked authoring form must compile to exactly the independently specified track.
    motion["audio_timeline"]["tracks"] = json!([]);
    motion["linked_audio_tracks"] = json!([{"clip":"video","id":"track","asset":"voice",
        "source_start_sample":0,"channel_map":[[1]]}]);
    fs::write(&input, serde_json::to_vec(&motion).unwrap()).unwrap();
    let linked_output = root.join("linked.json");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "motion",
            "compile",
            input.to_str().unwrap(),
            "--output",
            linked_output.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let linked_json: serde_json::Value =
        serde_json::from_slice(&fs::read(&linked_output).unwrap()).unwrap();
    let manual_json: serde_json::Value =
        serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
    assert_eq!(linked_json, manual_json);
    let linked = rve_project::Project::open(&linked_output).unwrap();
    let mut audio = linked.audio_inputs.timeline_source(&linked.scene).unwrap();
    let mut linked_samples = Vec::new();
    while let Some(block) = audio.read_block(777).unwrap() {
        linked_samples.extend(block.samples);
    }
    assert_eq!(linked_samples, samples);

    // Fractional-FPS frame starts use independent floor boundaries in the scene audio clock.
    motion["fps"] = json!({"numerator":30000,"denominator":1001});
    fs::write(&input, serde_json::to_vec(&motion).unwrap()).unwrap();
    let fractional_output = root.join("fractional.json");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "motion",
            "compile",
            input.to_str().unwrap(),
            "--output",
            fractional_output.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let fractional = rve_project::Project::open(&fractional_output).unwrap();
    let mut renderer = rve_render::Renderer::new_with_inputs(
        &fractional.scene,
        fractional.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap();
    let provider = fractional.render_inputs.clip_provider("clip").unwrap();
    for (frame, index) in [(5, 10), (6, 12), (7, 14), (15, 30)] {
        let expected = provider
            .frame_at(index * 1001, NonZeroU32::new(30000).unwrap())
            .unwrap()
            .unwrap()
            .identity();
        assert_eq!(
            renderer
                .prepare_frame(&fractional.scene, frame)
                .unwrap()
                .clip_identities()[0]
                .1,
            expected
        );
    }
    let audio = fractional
        .audio_inputs
        .timeline_source(&fractional.scene)
        .unwrap();
    let cues = audio
        .map_word_cues(
            "track",
            &[WordCue {
                text: "fractional".into(),
                start_sample: 6406,
                end_sample: 6408,
            }],
        )
        .unwrap();
    // floor(5 * 48000 * 1001 / 30000) + 6406 / 2 = floor(7 * 48000 * 1001 / 30000).
    assert_eq!((cues[0].start_sample, cues[0].end_sample), (11211, 11212));

    // The same child definition is reused with distinct nested offsets and root windows.
    let mut nested = motion.clone();
    nested["components"] = json!([
        {"id":"inner","width":320,"height":180,"duration_frames":24,"elements":[
            {"id":"nested-video","kind":"video_clip","asset":"clip","x":0,"y":0,"width":320,"height":180,
             "start_frame":4,"end_frame":20,"clip":{"source_fps":{"numerator":30000,"denominator":1001},
             "source_start_frame":10,"source_frames":40,"playback_rate":{"numerator":2,"denominator":1}}}]},
        {"id":"outer","width":320,"height":180,"duration_frames":24,"elements":[
            {"id":"child","kind":"component","component":"inner","x":0,"y":0,
             "start_frame":3,"end_frame":18,"playback_start_frame":6}]}
    ]);
    nested["scenes"] = json!([{"id":"one","duration_frames":40,"elements":[
        {"id":"first","kind":"component","component":"outer","x":0,"y":0,"start_frame":5,"end_frame":20,"playback_start_frame":7},
        {"id":"second","kind":"component","component":"outer","x":0,"y":0,"start_frame":20,"end_frame":30}
    ]}]);
    nested["linked_audio_tracks"] = json!([
        {"instance_path":["first","child"],"clip":"nested-video","id":"a","asset":"voice","source_start_sample":19219,"channel_map":[[1]]},
        {"instance_path":["second","child"],"clip":"nested-video","id":"b","asset":"voice","source_start_sample":6406,"channel_map":[[1]]}
    ]);
    fs::write(&input, serde_json::to_vec(&nested).unwrap()).unwrap();
    let nested_output = root.join("nested.json");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "motion",
            "compile",
            input.to_str().unwrap(),
            "--output",
            nested_output.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let project = rve_project::Project::open(&nested_output).unwrap();
    let tracks = &project.scene.audio.as_ref().unwrap().tracks;
    assert_eq!((tracks[0].start_frame, tracks[0].end_frame), (5, 15));
    assert_eq!((tracks[1].start_frame, tracks[1].end_frame), (23, 30));
    let mut renderer = rve_render::Renderer::new_with_inputs(
        &project.scene,
        project.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap();
    let provider = project.render_inputs.clip_provider("clip").unwrap();
    for (frame, index) in [(5, 22), (6, 24), (14, 40), (23, 14), (29, 26)] {
        let expected = provider
            .frame_at(index * 1001, NonZeroU32::new(30000).unwrap())
            .unwrap()
            .unwrap()
            .identity();
        assert_eq!(
            renderer
                .prepare_frame(&project.scene, frame)
                .unwrap()
                .clip_identities()[0]
                .1,
            expected,
            "frame {frame}"
        );
    }
    for frame in [4, 15, 22, 30] {
        assert!(
            renderer
                .prepare_frame(&project.scene, frame)
                .unwrap()
                .clip_identities()
                .is_empty()
        );
    }
    let mut linked_audio = project
        .audio_inputs
        .timeline_source(&project.scene)
        .unwrap();
    let cues = linked_audio
        .map_word_cues(
            "a",
            &[WordCue {
                text: "nested".into(),
                start_sample: 25625,
                end_sample: 25627,
            }],
        )
        .unwrap();
    assert_eq!((cues[0].start_sample, cues[0].end_sample), (11211, 11212));
    let mut linked_samples = Vec::new();
    while let Some(block) = linked_audio.read_block(701).unwrap() {
        linked_samples.extend(block.samples);
    }
    nested
        .as_object_mut()
        .unwrap()
        .remove("linked_audio_tracks");
    nested["audio_timeline"]["tracks"] = json!([
        {"id":"a","asset":"voice","start_frame":5,"end_frame":15,"source_start_sample":19219,"channel_map":[[1]],"playback_rate":{"numerator":2,"denominator":1}},
        {"id":"b","asset":"voice","start_frame":23,"end_frame":30,"source_start_sample":6406,"channel_map":[[1]],"playback_rate":{"numerator":2,"denominator":1}}
    ]);
    fs::write(&input, serde_json::to_vec(&nested).unwrap()).unwrap();
    let reference = root.join("nested-manual.json");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "motion",
            "compile",
            input.to_str().unwrap(),
            "--output",
            reference.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let manual = rve_project::Project::open(&reference).unwrap();
    let mut manual_audio = manual.audio_inputs.timeline_source(&manual.scene).unwrap();
    let mut manual_samples = Vec::new();
    while let Some(block) = manual_audio.read_block(1024).unwrap() {
        manual_samples.extend(block.samples);
    }
    assert_eq!(linked_samples, manual_samples);
}
