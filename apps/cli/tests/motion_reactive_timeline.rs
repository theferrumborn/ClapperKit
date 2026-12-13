//! Verify shader-scene reactive clocks against independently generated PCM.
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn reactive_shader_scenes_follow_global_audio_clock() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = base.join(".tmp").join(format!(
        "reactive-shader-{}-{}",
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
    let tick = |f: u64| f * 48000 * 1001 / 30000;
    let frames = tick(12) as u32;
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
    for frame in 0..12 {
        for _ in tick(frame)..tick(frame + 1) {
            wav.extend_from_slice(&((frame * 1900) as i16).to_le_bytes());
        }
    }
    fs::write(root.join("analysis.wav"), &wav).unwrap();
    let element = |id: &str, color: &str| json!({"id":id,"kind":"rect","x":8,"y":4,"width":20,"height":20,"color":color,"reactive":{"property":"scale_x","amount":0.5}});
    let input = json!({"format_version":1,"name":"reactive shader","width":64,"height":32,"fps":{"numerator":30000,"denominator":1001},
      "background":"#000000","theme":{"text":"#ffffff","accent":"#ffffff","muted":"#ffffff"},"font":{"path":"font.ttf","family":"Noto Sans"},
      "audio":{"path":"analysis.wav"},
      "audio_timeline":{"sample_rate":48000,"channels":1,"assets":[{"id":"a","path":"analysis.wav"}],"tracks":[{"id":"track","asset":"a","start_frame":0,"end_frame":12,"channel_map":[[1]]}],"word_cues":[]},
      "scenes":[{"id":"a","duration_frames":8,"elements":[element("a1","#ff0000")]},
        {"id":"b","duration_frames":8,"transition":{"kind":"whip-pan","frames":3,"ease":"none"},"elements":[element("b1","#0000ff")]},
        {"id":"c","duration_frames":8,"transition":{"kind":"chromatic-split","frames":3,"ease":"none"},"elements":[element("c1","#00ff00")]}]});
    let source = root.join("motion.json");
    let timeline = root.join("timeline.json");
    fs::write(&source, serde_json::to_vec(&input).unwrap()).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["motion", "compile-timeline"])
        .arg(&source)
        .arg("--output")
        .arg(&timeline)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let manifest: Value = serde_json::from_slice(&fs::read(&timeline).unwrap()).unwrap();
    assert_eq!(manifest["analysis_source"], "analysis.wav");
    let mut analysis_only = input.clone();
    analysis_only
        .as_object_mut()
        .unwrap()
        .remove("audio_timeline");
    let analysis_only_path = root.join("analysis-only.json");
    let analysis_only_timeline = root.join("analysis-only-timeline.json");
    fs::write(
        &analysis_only_path,
        serde_json::to_vec(&analysis_only).unwrap(),
    )
    .unwrap();
    let compiled = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["motion", "compile-timeline"])
        .arg(&analysis_only_path)
        .arg("--output")
        .arg(&analysis_only_timeline)
        .output()
        .unwrap();
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let analysis_manifest: Value =
        serde_json::from_slice(&fs::read(&analysis_only_timeline).unwrap()).unwrap();
    assert!(analysis_manifest.get("audio_scene").is_none());
    let mut mixed_input = input.clone();
    mixed_input["scenes"][1]["elements"][0]
        .as_object_mut()
        .unwrap()
        .remove("reactive");
    let mixed_recipe = root.join("mixed.json");
    let mixed_timeline = root.join("mixed-timeline.json");
    fs::write(&mixed_recipe, serde_json::to_vec(&mixed_input).unwrap()).unwrap();
    let mixed = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["motion", "compile-timeline"])
        .arg(&mixed_recipe)
        .arg("--output")
        .arg(&mixed_timeline)
        .output()
        .unwrap();
    assert!(
        mixed.status.success(),
        "{}",
        String::from_utf8_lossy(&mixed.stderr)
    );
    let mixed_manifest: Value =
        serde_json::from_slice(&fs::read(&mixed_timeline).unwrap()).unwrap();
    let mixed_scene: Value = serde_json::from_slice(
        &fs::read(root.join(mixed_manifest["scenes"][1]["scene"].as_str().unwrap())).unwrap(),
    )
    .unwrap();
    assert!(
        !mixed_scene["layers"][0]["animations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|track| track["property"] == "scale_x")
    );
    let protected = |out: &Path| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("transition-render")
            .args(["--video-codec", "av1"])
            .arg(&analysis_only_timeline)
            .args(["--backend", "cpu", "--output"])
            .arg(out)
            .output()
            .unwrap()
    };
    assert!(!protected(&root.join("analysis.wav")).status.success());
    assert_eq!(fs::read(root.join("analysis.wav")).unwrap(), wav);
    #[cfg(unix)]
    {
        let alias = root.join("analysis-hardlink.wav");
        fs::hard_link(root.join("analysis.wav"), &alias).unwrap();
        assert!(!protected(&alias).status.success());
        assert_eq!(fs::read(&alias).unwrap(), wav);
        let symlink = root.join("analysis-symlink.wav");
        std::os::unix::fs::symlink(root.join("analysis.wav"), &symlink).unwrap();
        let mut symlink_input = analysis_only.clone();
        symlink_input["audio"]["path"] = json!("analysis-symlink.wav");
        let symlink_recipe = root.join("symlink.json");
        let symlink_timeline = root.join("symlink-timeline.json");
        fs::write(&symlink_recipe, serde_json::to_vec(&symlink_input).unwrap()).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(["motion", "compile-timeline"])
            .arg(&symlink_recipe)
            .arg("--output")
            .arg(&symlink_timeline)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let result = Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("transition-render")
            .args(["--video-codec", "av1"])
            .arg(&symlink_timeline)
            .args(["--backend", "cpu", "--output"])
            .arg(root.join("analysis.wav"))
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("analysis audio"));
        assert_eq!(fs::read(root.join("analysis.wav")).unwrap(), wav);
    }
    let mut projects = Vec::new();
    for (index, start) in [0_u64, 5, 10].into_iter().enumerate() {
        let path = root.join(manifest["scenes"][index]["scene"].as_str().unwrap());
        let scene: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let tracks = scene["layers"][0]["animations"].as_array().unwrap();
        let keys = tracks.iter().find(|t| t["property"] == "scale_x").unwrap()["keyframes"]
            .as_array()
            .unwrap();
        assert_eq!(keys.len(), 8);
        for (local, key) in keys.iter().enumerate() {
            let global = start + local as u64;
            let amplitude = if global < 12 { global * 1900 } else { 0 };
            let expected = 1.0 + 0.5 * amplitude as f64 / 32768.0;
            assert!(
                (key["value"].as_f64().unwrap() - expected).abs() < 1e-10,
                "scene {index} local {local}"
            );
        }
        projects.push(rve_project::Project::open(&path).unwrap());
    }
    let render = |i: usize, frame: u64| {
        rve_render::Renderer::new_with_inputs(
            &projects[i].scene,
            projects[i].render_inputs.clone(),
            rve_render::Backend::Cpu,
        )
        .unwrap()
        .render(&projects[i].scene, frame)
        .unwrap()
    };
    let expected = rve_render::whip_pan_reference(&render(0, 6), &render(1, 1), 1.0 / 3.0).unwrap();
    let preview = |path: &Path, backend: &str| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("transition-timeline-preview")
            .arg(&timeline)
            .args(["--frame", "6", "--backend", backend, "--output"])
            .arg(path)
            .output()
            .unwrap()
    };
    let cpu = root.join("cpu.png");
    let result = preview(&cpu, "cpu");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let actual =
        rve_graphics::rasterize_png(&fs::read(&cpu).unwrap(), &Default::default()).unwrap();
    assert_eq!(actual.rgba, expected.rgba);
    let backend = if std::env::var_os("RVE_VERIFY_TRANSITION_GPU").is_some() {
        let gpu = root.join("gpu.png");
        let result = preview(&gpu, "gpu");
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let gpu =
            rve_graphics::rasterize_png(&fs::read(gpu).unwrap(), &Default::default()).unwrap();
        assert!(
            actual
                .rgba
                .iter()
                .zip(gpu.rgba.iter())
                .all(|(a, b)| a.abs_diff(*b) <= 3)
        );
        "gpu"
    } else {
        "cpu"
    };
    if std::env::var_os("RVE_VERIFY_REACTIVE_SHADER").is_none() {
        return;
    }
    let output = root.join("output.mp4");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("transition-render")
        .args(["--video-codec", "av1"])
        .arg(&timeline)
        .args(["--backend", backend, "--output"])
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    // Decode actual output in-process, retaining every timestamp.
    let verified_output = rve_media_oracle::Media::read(&output).unwrap();
    let decoded = verified_output.samples;
    let samples = decoded;
    assert_eq!(samples.len() as u64, tick(18));
    for (n, actual) in samples.iter().enumerate() {
        let frame = (0..12).find(|f| n as u64 >= tick(*f) && (n as u64) < tick(*f + 1));
        let expected = frame.map_or(0, |f| {
            ((f * 1900) as f64 * 32767.0 / 32768.0).round() as i16
        });
        assert!(
            actual.abs_diff(expected) <= 1,
            "sample {n}: {actual} vs {expected}"
        );
    }
    let video = verified_output.rgb;
    assert_eq!(video.len(), 64 * 32 * 3 * 18);
    let pixel = |frame: usize| {
        let n = (frame * 64 * 32 + 12 * 64 + 16) * 3;
        &video[n..n + 3]
    };
    assert!(pixel(0)[0] > 180 && pixel(0)[1] < 60);
    assert!(pixel(17)[1] > 180 && pixel(17)[0] < 60);
    let probe = verified_output.pts.clone();
    let times = probe;
    assert_eq!(times.len(), 18);
    for (i, t) in times.iter().enumerate() {
        assert!((t - i as f64 * 1001.0 / 30000.0).abs() < 0.000001);
    }
}
