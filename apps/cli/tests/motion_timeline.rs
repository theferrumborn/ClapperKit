//! Verify that motion recipes become independent scenes and real shader timelines.
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn compiled_motion_timeline_previews_and_exports() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = base.join(".tmp").join(format!(
        "motion-sequence-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&root).unwrap();
    fs::copy(
        base.join("examples/collage-cutout/assets/fonts/NotoSans-Regular.ttf"),
        root.join("font.ttf"),
    )
    .unwrap();
    let input = root.join("motion.json");
    let recipe = json!({"format_version":1,"name":"sequence","width":64,"height":32,"fps":{"numerator":30,"denominator":1},
    "background":"#000000","theme":{"text":"#ffffff","accent":"#ffffff","muted":"#ffffff"},"font":{"path":"font.ttf","family":"Noto Sans"},
    "variables":[{"id":"left","type":"number","default":8}],"bindings":[{"pointer":"/scenes/0/elements/0/x","variable":"left"}],
    "components":[{"id":"badge","width":20,"height":20,"duration_frames":8,"elements":[{"id":"box","kind":"rect","x":0,"y":0,"width":20,"height":20,"color":"#0000ff"}]}],
    "scenes":[
      {"id":"a","duration_frames":8,"elements":[{"id":"box","kind":"rect","x":0,"y":4,"width":20,"height":20,"color":"#ff0000"}]},
      {"id":"b","duration_frames":8,"transition":{"kind":"whip-pan","frames":3,"ease":"none"},"elements":[{"id":"badge1","kind":"component","component":"badge","x":24,"y":4}]},
      {"id":"c","duration_frames":8,"transition":{"kind":"chromatic-split","frames":3,"ease":"none"},"elements":[{"id":"box","kind":"rect","x":36,"y":4,"width":20,"height":20,"color":"#00ff00"}]}
    ]});
    let original = serde_json::to_vec(&recipe).unwrap();
    fs::write(&input, &original).unwrap();
    let vars = root.join("variables.json");
    fs::write(&vars, br#"{"left":12}"#).unwrap();
    let timeline = root.join("timeline.json");
    let compile = |source: &Path, out: &Path| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(["motion", "compile-timeline"])
            .arg(source)
            .arg("--output")
            .arg(out)
            .args(["--variables", vars.to_str().unwrap()])
            .output()
            .unwrap()
    };
    let result = compile(&input, &timeline);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let metadata: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(metadata["duration_frames"], 18);
    assert_eq!(fs::read(&input).unwrap(), original);
    let manifest_bytes = fs::read(&timeline).unwrap();
    let manifest: Value = serde_json::from_slice(&manifest_bytes).unwrap();
    assert_eq!(manifest["version"], 3);
    assert_eq!(manifest["scenes"][1]["transition"]["shader"], "whip-pan");
    assert_eq!(
        manifest["scenes"][2]["transition"]["shader"],
        "chromatic-split"
    );
    assert!(!compile(&input, &timeline).status.success());
    assert_eq!(fs::read(&timeline).unwrap(), manifest_bytes);
    let render = |index: usize, frame| {
        let project = rve_project::Project::open(
            &root.join(manifest["scenes"][index]["scene"].as_str().unwrap()),
        )
        .unwrap();
        rve_render::Renderer::new_with_inputs(
            &project.scene,
            project.render_inputs.clone(),
            rve_render::Backend::Cpu,
        )
        .unwrap()
        .render(&project.scene, frame)
        .unwrap()
    };
    let first = render(0, 0);
    // A variable override changes the scene's geometry before isolated compilation.
    assert_eq!(
        &first.rgba[(8 * 64 + 10) * 4..(8 * 64 + 11) * 4],
        &[0, 0, 0, 255]
    );
    assert_eq!(
        &first.rgba[(8 * 64 + 14) * 4..(8 * 64 + 15) * 4],
        &[255, 0, 0, 255]
    );
    // Compare timeline frames against independently rendered scene-local clocks and shader references.
    for (frame, expected) in [
        (
            6,
            rve_render::whip_pan_reference(&render(0, 6), &render(1, 1), 1.0 / 3.0).unwrap(),
        ),
        (
            11,
            rve_render::chromatic_split_reference(&render(1, 6), &render(2, 1), 1.0 / 3.0).unwrap(),
        ),
    ] {
        let png = root.join(format!("preview-{frame}.png"));
        let run = |out: &Path, backend: &str| {
            Command::new(env!("CARGO_BIN_EXE_rve"))
                .arg("transition-timeline-preview")
                .arg(&timeline)
                .args([
                    "--frame",
                    &frame.to_string(),
                    "--backend",
                    backend,
                    "--output",
                ])
                .arg(out)
                .output()
                .unwrap()
        };
        let output = run(&png, "cpu");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let actual =
            rve_graphics::rasterize_png(&fs::read(&png).unwrap(), &Default::default()).unwrap();
        assert_eq!(actual.rgba, expected.rgba);
        let bytes = fs::read(&png).unwrap();
        assert!(!run(&png, "cpu").status.success());
        assert_eq!(fs::read(&png).unwrap(), bytes);
        assert!(!run(&input, "cpu").status.success());
        assert_eq!(fs::read(&input).unwrap(), original);
        if std::env::var_os("RVE_VERIFY_TRANSITION_GPU").is_some() {
            let gpu = root.join(format!("gpu-{frame}.png"));
            let output = run(&gpu, "gpu");
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let gpu =
                rve_graphics::rasterize_png(&fs::read(gpu).unwrap(), &Default::default()).unwrap();
            let max = actual
                .rgba
                .iter()
                .zip(gpu.rgba.iter())
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            assert!(max <= 3, "GPU/CPU max difference {max}");
        }
    }
    for version in [1, 2] {
        let legacy = root.join(format!("legacy-{version}.json"));
        let document = json!({"version":version,
            "from":{"scene":manifest["scenes"][0]["scene"],"start_frame":0,"duration_frames":8},
            "to":{"scene":manifest["scenes"][1]["scene"],"start_frame":0,"duration_frames":8},
            "transition_frames":3,"ease":"none"});
        fs::write(&legacy, serde_json::to_vec(&document).unwrap()).unwrap();
        let output = root.join(format!("legacy-{version}.png"));
        let result = Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("transition-timeline-preview")
            .arg(&legacy)
            .args(["--frame", "6", "--backend", "cpu", "--output"])
            .arg(&output)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let actual =
            rve_graphics::rasterize_png(&fs::read(output).unwrap(), &Default::default()).unwrap();
        let expected =
            rve_render::flash_through_white_reference(&render(0, 6), &render(1, 1), 1.0 / 3.0)
                .unwrap();
        assert_eq!(actual.rgba, expected.rgba);
    }
    for (name, bad) in [
        ("audio", {
            let mut x = recipe.clone();
            x["scenes"][0]["elements"][0]["reactive"] = json!({"property":"scale_x","amount":0.5});
            x
        }),
        ("shader", {
            let mut x = recipe.clone();
            x["scenes"][1]["transition"]["kind"] = json!("fade");
            x
        }),
        ("ease", {
            let mut x = recipe.clone();
            x["scenes"][1]["transition"]["ease"] = json!("unsupported");
            x
        }),
        ("overlap", {
            let mut x = recipe.clone();
            x["scenes"][1]["transition"]["frames"] = json!(7);
            x["scenes"][2]["transition"]["frames"] = json!(7);
            x
        }),
    ] {
        let path = root.join(format!("{name}.json"));
        fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
        let out = root.join(format!("{name}-timeline.json"));
        let failure = compile(&path, &out);
        assert!(!failure.status.success(), "{name} unexpectedly compiled");
        assert!(!out.exists());
    }
    if std::env::var_os("RVE_VERIFY_MOTION_SEQUENCE").is_none() {
        return;
    }
    let video = root.join("video.mp4");
    let backend = if std::env::var_os("RVE_VERIFY_TRANSITION_GPU").is_some() {
        "gpu"
    } else {
        "cpu"
    };
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("transition-render")
        .args(["--video-codec", "av1"])
        .arg(&timeline)
        .args([
            "--output",
            video.to_str().unwrap(),
            "--backend",
            backend,
            "--quantizer",
            "20",
        ])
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
    let times = probe;
    assert_eq!(times.len(), 18);
    for (i, t) in times.iter().enumerate() {
        assert!((t - i as f64 / 30.0).abs() < 0.000001);
    }
    let decoded = verified_video.rgb;
    assert_eq!(decoded.len(), 64 * 32 * 3 * 18);
    // Independently decoded endpoints retain the intended scene colors.
    let pixel = |frame: usize, x: usize| {
        let offset = (frame * 64 * 32 + 12 * 64 + x) * 3;
        &decoded[offset..offset + 3]
    };
    let red = pixel(0, 18);
    let blue = pixel(8, 30);
    let green = pixel(17, 44);
    assert!(red[0] > 180 && red[1] < 60 && red[2] < 60, "{red:?}");
    assert!(blue[2] > 180 && blue[0] < 60 && blue[1] < 60, "{blue:?}");
    assert!(
        green[1] > 180 && green[0] < 60 && green[2] < 60,
        "{green:?}"
    );
}

#[test]
fn motion_global_audio_uses_master_clock() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = base.join(".tmp").join(format!(
        "motion-global-audio-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&root).unwrap();
    fs::copy(
        base.join("examples/collage-cutout/assets/fonts/NotoSans-Regular.ttf"),
        root.join("font.ttf"),
    )
    .unwrap();
    let value = |n: u64| -> i16 { 3000 + (n % 733) as i16 };
    let mut wav = Vec::new();
    let frames = 32000_u32;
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
    for n in 0..frames {
        wav.extend_from_slice(&value(u64::from(n)).to_le_bytes());
    }
    fs::write(root.join("music.wav"), &wav).unwrap();
    let recipe = json!({"format_version":1,"name":"global music","width":32,"height":24,
        "fps":{"numerator":30000,"denominator":1001},"background":"#000000",
        "theme":{"text":"#ffffff","accent":"#ffffff","muted":"#ffffff"},"font":{"path":"font.ttf","family":"Noto Sans"},
        "audio_timeline":{"sample_rate":48000,"channels":1,"assets":[{"id":"music","path":"music.wav"}],
          "tracks":[{"id":"track","asset":"music","start_frame":2,"end_frame":16,"source_start_sample":47,"channel_map":[[1]]}],"word_cues":[]},
        "scenes":[{"id":"a","duration_frames":8,"elements":[{"id":"a1","kind":"rect","x":1,"y":1,"width":8,"height":8,"color":"#ff0000"}]},
          {"id":"b","duration_frames":8,"transition":{"kind":"whip-pan","frames":3},"elements":[{"id":"b1","kind":"rect","x":2,"y":1,"width":8,"height":8,"color":"#00ff00"}]},
          {"id":"c","duration_frames":8,"transition":{"kind":"chromatic-split","frames":3},"elements":[{"id":"c1","kind":"rect","x":3,"y":1,"width":8,"height":8,"color":"#0000ff"}]}]});
    let input = root.join("motion.json");
    fs::write(&input, serde_json::to_vec(&recipe).unwrap()).unwrap();
    let timeline = root.join("timeline.json");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["motion", "compile-timeline"])
        .arg(&input)
        .arg("--output")
        .arg(&timeline)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["scenes"].as_array().unwrap().len(), 3);
    assert!(
        report["audio_scene"]
            .as_str()
            .unwrap()
            .ends_with("timeline.json.audio.json")
    );
    let manifest: Value = serde_json::from_slice(&fs::read(&timeline).unwrap()).unwrap();
    let audio_path = root.join(manifest["audio_scene"].as_str().unwrap());
    let audio: Value = serde_json::from_slice(&fs::read(&audio_path).unwrap()).unwrap();
    assert_eq!(audio["duration_frames"], 18);
    assert_eq!(audio["audio"]["tracks"][0]["source_start_sample"], 47);
    let mut invalid_audio = audio.clone();
    invalid_audio["duration_frames"] = json!(17);
    fs::write(
        root.join("wrong-duration.json"),
        serde_json::to_vec(&invalid_audio).unwrap(),
    )
    .unwrap();
    let mut invalid_manifest = manifest.clone();
    invalid_manifest["audio_scene"] = json!("wrong-duration.json");
    let invalid_path = root.join("invalid.json");
    fs::write(
        &invalid_path,
        serde_json::to_vec(&invalid_manifest).unwrap(),
    )
    .unwrap();
    let rejected = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("transition-timeline-preview")
        .arg(&invalid_path)
        .args(["--frame", "0", "--backend", "cpu", "--output"])
        .arg(root.join("invalid.png"))
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("exact duration"));
    assert!(!root.join("invalid.png").exists());
    for clip in manifest["scenes"].as_array().unwrap() {
        let scene: Value =
            serde_json::from_slice(&fs::read(root.join(clip["scene"].as_str().unwrap())).unwrap())
                .unwrap();
        assert!(scene.get("audio").is_none());
    }
    if std::env::var_os("RVE_VERIFY_MOTION_SEQUENCE").is_none() {
        return;
    }
    let backend = if std::env::var_os("RVE_VERIFY_TRANSITION_GPU").is_some() {
        "gpu"
    } else {
        "cpu"
    };
    let run = |destination: &Path| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("transition-render")
            .args(["--video-codec", "av1"])
            .arg(&timeline)
            .args(["--backend", backend, "--output"])
            .arg(destination)
            .output()
            .unwrap()
    };
    assert!(!run(&root.join("music.wav")).status.success());
    assert_eq!(fs::read(root.join("music.wav")).unwrap(), wav);
    assert!(!run(&audio_path).status.success());
    let output = root.join("output.mp4");
    let result = run(&output);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    // Decode actual output in-process, retaining every timestamp.
    let verified_output = rve_media_oracle::Media::read(&output).unwrap();
    let decoded = verified_output.samples;
    let samples = decoded;
    let tick = |f: u64| f * 48000 * 1001 / 30000;
    assert_eq!(samples.len() as u64, tick(18));
    // An absolute-clock track must remain continuous across both shader overlaps.
    for (n, actual) in samples.iter().enumerate() {
        let n = n as u64;
        let expected = if n >= tick(2) && n < tick(16) {
            (f64::from(value(47 + n - tick(2))) * 32767.0 / 32768.0).round() as i16
        } else {
            0
        };
        assert!(
            actual.abs_diff(expected) <= 1,
            "sample {n}: {actual} != {expected}"
        );
    }
}
