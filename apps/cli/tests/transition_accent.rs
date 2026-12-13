//! Verify accent-aware iris/ripple across motion, legacy timelines, previews and AV1/PCM.
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn accent_shaders_preserve_per_boundary_colors() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = base.join(".tmp").join(format!(
        "accent-shader-{}-{}",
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
    let count = 72_000_u32;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + count * 2).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&48000_u32.to_le_bytes());
    wav.extend_from_slice(&96000_u32.to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(count * 2).to_le_bytes());
    for _ in 0..count {
        wav.extend_from_slice(&8192_i16.to_le_bytes());
    }
    fs::write(root.join("tone.wav"), wav).unwrap();
    let recipe = json!({"format_version":1,"name":"accent transitions","width":64,"height":32,"fps":{"numerator":30,"denominator":1},
      "background":"#102030","theme":{"text":"#ffffff","accent":"#ffffff","muted":"#ffffff"},"font":{"path":"font.ttf","family":"Noto Sans"},
      "audio_timeline":{"sample_rate":48000,"channels":1,"assets":[{"id":"a","path":"tone.wav"}],"tracks":[{"id":"tone","asset":"a","start_frame":0,"end_frame":43,"channel_map":[[1]]}],"word_cues":[]},
      "scenes":[{"id":"a","duration_frames":8,"elements":[{"id":"a1","kind":"rect","x":4,"y":4,"width":20,"height":20,"color":"#ff3010"}]},
        {"id":"b","duration_frames":8,"transition":{"kind":"sdf-iris","frames":3,"ease":"none","accent":"#f04010"},"elements":[{"id":"b1","kind":"rect","x":24,"y":4,"width":20,"height":20,"color":"#20a0ff"}]},
        {"id":"c","duration_frames":8,"transition":{"kind":"ripple-waves","frames":3,"ease":"none","accent":"#2070e0"},"elements":[{"id":"c1","kind":"rect","x":40,"y":4,"width":20,"height":20,"color":"#40ee70"}]},
        {"id":"d","duration_frames":8,"transition":{"kind":"light-leak","frames":3,"ease":"none","accent":"#fa8020"},"elements":[{"id":"d1","kind":"rect","x":20,"y":4,"width":20,"height":20,"color":"#ee40c0"}]},
        {"id":"e","duration_frames":8,"transition":{"frames":3,"ease":"none"},"elements":[{"id":"e1","kind":"rect","x":10,"y":4,"width":20,"height":20,"color":"#e0cf20"}]},
        {"id":"f","duration_frames":8,"transition_frames":3,"elements":[{"id":"f1","kind":"rect","x":30,"y":4,"width":20,"height":20,"color":"#72caed"}]},
        {"id":"g","duration_frames":8,"transition":{"kind":"ridged-burn","frames":3,"ease":"none","accent":"#e05813"},"elements":[{"id":"g1","kind":"rect","x":12,"y":6,"width":20,"height":20,"color":"#5070df"}]},
        {"id":"h","duration_frames":8,"transition":{"kind":"swirl-vortex","frames":3,"ease":"none"},"elements":[{"id":"h1","kind":"rect","x":32,"y":6,"width":20,"height":20,"color":"#df7050"}]}]});
    let input = root.join("motion.json");
    let timeline = root.join("timeline.json");
    fs::write(&input, serde_json::to_vec(&recipe).unwrap()).unwrap();
    let compile = |input: &Path, output: &Path| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(["motion", "compile-timeline"])
            .arg(input)
            .arg("--output")
            .arg(output)
            .output()
            .unwrap()
    };
    let result = compile(&input, &timeline);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let manifest: Value = serde_json::from_slice(&fs::read(&timeline).unwrap()).unwrap();
    assert_eq!(manifest["scenes"][1]["transition"]["accent"], "#f04010");
    assert_eq!(manifest["scenes"][2]["transition"]["accent"], "#2070e0");
    assert_eq!(manifest["scenes"][3]["transition"]["shader"], "light-leak");
    assert_eq!(manifest["scenes"][3]["transition"]["accent"], "#fa8020");
    assert_eq!(manifest["scenes"][4]["transition"]["shader"], "crossfade");
    assert_eq!(manifest["scenes"][5]["transition"]["shader"], "crossfade");
    assert_eq!(manifest["scenes"][6]["transition"]["shader"], "ridged-burn");
    assert_eq!(manifest["scenes"][6]["transition"]["accent"], "#e05813");
    assert_eq!(
        manifest["scenes"][7]["transition"]["shader"],
        "swirl-vortex"
    );
    let paths: Vec<_> = manifest["scenes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|scene| root.join(scene["scene"].as_str().unwrap()))
        .collect();
    let projects: Vec<_> = paths
        .iter()
        .map(|path| rve_project::Project::open(path).unwrap())
        .collect();
    let render = |i: usize, n: u64| {
        rve_render::Renderer::new_with_inputs(
            &projects[i].scene,
            projects[i].render_inputs.clone(),
            rve_render::Backend::Cpu,
        )
        .unwrap()
        .render(&projects[i].scene, n)
        .unwrap()
    };
    let first = rve_render::sdf_iris_reference(
        &render(0, 6),
        &render(1, 1),
        1.0 / 3.0,
        rve_render::TransitionColors::from_hex("#f04010").unwrap(),
    )
    .unwrap();
    let second = rve_render::ripple_waves_reference(
        &render(1, 6),
        &render(2, 1),
        1.0 / 3.0,
        rve_render::TransitionColors::from_hex("#2070e0").unwrap(),
    )
    .unwrap();
    let third = rve_render::light_leak_reference(
        &render(2, 6),
        &render(3, 1),
        1.0 / 3.0,
        rve_render::TransitionColors::from_hex("#fa8020").unwrap(),
    )
    .unwrap();
    let fourth = rve_render::crossfade_reference(&render(3, 6), &render(4, 1), 1.0 / 3.0).unwrap();
    // The shorthand uses the timeline default power2.inOut at one-third progress.
    let fifth = rve_render::crossfade_reference(&render(4, 6), &render(5, 1), 4.0 / 27.0).unwrap();
    let sixth = rve_render::ridged_burn_reference(
        &render(5, 6),
        &render(6, 1),
        1.0 / 3.0,
        rve_render::TransitionColors::from_hex("#e05813").unwrap(),
    )
    .unwrap();
    let seventh =
        rve_render::swirl_vortex_reference(&render(6, 6), &render(7, 1), 1.0 / 3.0).unwrap();
    let preview = |frame: u64, output: &Path, backend: &str| {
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
            .arg(output)
            .output()
            .unwrap()
    };
    for (frame, expected) in [
        (6, &first),
        (11, &second),
        (16, &third),
        (21, &fourth),
        (26, &fifth),
        (31, &sixth),
        (36, &seventh),
    ] {
        let path = root.join(format!("cpu-{frame}.png"));
        let result = preview(frame, &path, "cpu");
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let actual =
            rve_graphics::rasterize_png(&fs::read(path).unwrap(), &Default::default()).unwrap();
        assert_eq!(actual.rgba, expected.rgba);
        if std::env::var_os("RVE_VERIFY_TRANSITION_GPU").is_some() {
            let path = root.join(format!("gpu-{frame}.png"));
            let result = preview(frame, &path, "gpu");
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            let gpu =
                rve_graphics::rasterize_png(&fs::read(path).unwrap(), &Default::default()).unwrap();
            assert!(
                gpu.rgba
                    .iter()
                    .zip(&actual.rgba)
                    .all(|(a, b)| a.abs_diff(*b) <= 3)
            );
        }
    }
    // An omitted shader means flash in v3 and the upstream crossfade in v4.
    let mut default_manifest = manifest.clone();
    default_manifest["scenes"][4]["transition"]
        .as_object_mut()
        .unwrap()
        .remove("shader");
    let flash =
        rve_render::flash_through_white_reference(&render(3, 6), &render(4, 1), 1.0 / 3.0).unwrap();
    assert_ne!(flash.rgba, fourth.rgba);
    for (version, expected) in [(3, &flash), (4, &fourth)] {
        default_manifest["version"] = json!(version);
        let input = root.join(format!("default-v{version}.json"));
        let output = root.join(format!("default-v{version}.png"));
        fs::write(&input, serde_json::to_vec(&default_manifest).unwrap()).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("transition-timeline-preview")
            .arg(&input)
            .args(["--frame", "21", "--backend", "cpu", "--output"])
            .arg(&output)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(
            rve_graphics::rasterize_png(&fs::read(output).unwrap(), &Default::default())
                .unwrap()
                .rgba,
            expected.rgba
        );
    }
    // An omitted transition remains a cut in v4, not an implicit crossfade.
    let mut cut_manifest = default_manifest.clone();
    cut_manifest["scenes"][4]
        .as_object_mut()
        .unwrap()
        .remove("transition");
    cut_manifest.as_object_mut().unwrap().remove("audio_scene");
    let cut_input = root.join("cut-v4.json");
    let cut_output = root.join("cut-v4.png");
    fs::write(&cut_input, serde_json::to_vec(&cut_manifest).unwrap()).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("transition-timeline-preview")
        .arg(&cut_input)
        .args(["--frame", "23", "--backend", "cpu", "--output"])
        .arg(&cut_output)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        rve_graphics::rasterize_png(&fs::read(cut_output).unwrap(), &Default::default())
            .unwrap()
            .rgba,
        render(4, 0).rgba
    );
    for version in [1, 2] {
        // Explicit crossfade is available to older versioned manifests too.
        let cross = root.join(format!("legacy-cross-{version}.json"));
        let cross_output = root.join(format!("legacy-cross-{version}.png"));
        fs::write(
            &cross,
            serde_json::to_vec(&json!({"version":version,
            "from":{"scene":manifest["scenes"][3]["scene"],"start_frame":0,"duration_frames":8},
            "to":{"scene":manifest["scenes"][4]["scene"],"start_frame":0,"duration_frames":8},
            "transition_frames":3,"shader":"crossfade","ease":"none"}))
            .unwrap(),
        )
        .unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("transition-timeline-preview")
            .arg(&cross)
            .args(["--frame", "6", "--backend", "cpu", "--output"])
            .arg(&cross_output)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(
            rve_graphics::rasterize_png(&fs::read(cross_output).unwrap(), &Default::default())
                .unwrap()
                .rgba,
            fourth.rgba
        );
        let legacy = root.join(format!("legacy-{version}.json"));
        let output = root.join(format!("legacy-{version}.png"));
        // Both forms accepted by upstream must survive the timeline path.
        let accent = if version == 1 { "#f04010" } else { "f04010" };
        fs::write(&legacy,serde_json::to_vec(&json!({"version":version,"from":{"scene":manifest["scenes"][0]["scene"],"start_frame":0,"duration_frames":8},
          "to":{"scene":manifest["scenes"][1]["scene"],"start_frame":0,"duration_frames":8},"transition_frames":3,"shader":"sdf-iris","ease":"none","accent":accent})).unwrap()).unwrap();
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
        assert_eq!(
            rve_graphics::rasterize_png(&fs::read(output).unwrap(), &Default::default())
                .unwrap()
                .rgba,
            first.rgba
        );
        // Both older timeline versions also accept the new effect and palette.
        let light = root.join(format!("legacy-light-{version}.json"));
        let light_output = root.join(format!("legacy-light-{version}.png"));
        fs::write(
            &light,
            serde_json::to_vec(&json!({"version":version,
            "from":{"scene":manifest["scenes"][2]["scene"],"start_frame":0,"duration_frames":8},
            "to":{"scene":manifest["scenes"][3]["scene"],"start_frame":0,"duration_frames":8},
            "transition_frames":3,"shader":"light-leak","ease":"none","accent":"#fa8020"}))
            .unwrap(),
        )
        .unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("transition-timeline-preview")
            .arg(&light)
            .args(["--frame", "6", "--backend", "cpu", "--output"])
            .arg(&light_output)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(
            rve_graphics::rasterize_png(&fs::read(light_output).unwrap(), &Default::default())
                .unwrap()
                .rgba,
            third.rgba
        );
    }
    let direct = root.join("direct.png");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["transition-preview", "--from-scene"])
        .arg(&paths[0])
        .args(["--from-frame", "6", "--to-scene"])
        .arg(&paths[1])
        .args([
            "--to-frame",
            "1",
            "--progress",
            "0.33333334",
            "--shader",
            "sdf-iris",
            "--accent",
            "#f04010",
            "--backend",
            "cpu",
            "--output",
        ])
        .arg(&direct)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        rve_graphics::rasterize_png(&fs::read(&direct).unwrap(), &Default::default())
            .unwrap()
            .rgba,
        first.rgba
    );
    let light_direct = root.join("light-direct.png");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["transition-preview", "--from-scene"])
        .arg(&paths[2])
        .args(["--from-frame", "6", "--to-scene"])
        .arg(&paths[3])
        .args([
            "--to-frame",
            "1",
            "--progress",
            "0.33333334",
            "--shader",
            "light-leak",
            "--accent",
            "#fa8020",
            "--backend",
            "cpu",
            "--output",
        ])
        .arg(&light_direct)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        rve_graphics::rasterize_png(&fs::read(light_direct).unwrap(), &Default::default())
            .unwrap()
            .rgba,
        third.rgba
    );
    let cross_direct = root.join("cross-direct.png");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["transition-preview", "--from-scene"])
        .arg(&paths[3])
        .args(["--from-frame", "6", "--to-scene"])
        .arg(&paths[4])
        .args([
            "--to-frame",
            "1",
            "--progress",
            "0.33333334",
            "--shader",
            "crossfade",
            "--backend",
            "cpu",
            "--output",
        ])
        .arg(&cross_direct)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        rve_graphics::rasterize_png(&fs::read(cross_direct).unwrap(), &Default::default())
            .unwrap()
            .rgba,
        fourth.rgba
    );
    // Direct preview and the compiled timeline must select the same noise palette.
    let burn_direct = root.join("burn-direct.png");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["transition-preview", "--from-scene"])
        .arg(&paths[5])
        .args(["--from-frame", "6", "--to-scene"])
        .arg(&paths[6])
        .args([
            "--to-frame",
            "1",
            "--progress",
            "0.33333334",
            "--shader",
            "ridged-burn",
            "--accent",
            "#e05813",
            "--backend",
            "cpu",
            "--output",
        ])
        .arg(&burn_direct)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        rve_graphics::rasterize_png(&fs::read(burn_direct).unwrap(), &Default::default())
            .unwrap()
            .rgba,
        sixth.rgba
    );
    // Direct CLI and motion timeline must select the same swirl.
    let swirl_direct = root.join("swirl-direct.png");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["transition-preview", "--from-scene"])
        .arg(&paths[6])
        .args(["--from-frame", "6", "--to-scene"])
        .arg(&paths[7])
        .args([
            "--to-frame",
            "1",
            "--progress",
            "0.33333334",
            "--shader",
            "swirl-vortex",
            "--backend",
            "cpu",
            "--output",
        ])
        .arg(&swirl_direct)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        rve_graphics::rasterize_png(&fs::read(swirl_direct).unwrap(), &Default::default())
            .unwrap()
            .rgba,
        seventh.rgba
    );
    let mut bad = recipe.clone();
    // Missing kind selects crossfade, but explicit unsupported kinds still fail before publication.
    bad["scenes"][4]["transition"]["kind"] = json!("");
    let invalid_kind = root.join("invalid-kind.json");
    let invalid_kind_out = root.join("invalid-kind-timeline.json");
    fs::write(&invalid_kind, serde_json::to_vec(&bad).unwrap()).unwrap();
    assert!(!compile(&invalid_kind, &invalid_kind_out).status.success());
    assert!(!invalid_kind_out.exists());
    assert!(
        !root
            .join("invalid-kind-timeline.json.scene-000.json")
            .exists()
    );
    bad = recipe.clone();
    bad["scenes"][4]["transition"]["kinde"] = json!("whip-pan");
    let typo_input = root.join("typo-kind.json");
    let typo_output = root.join("typo-kind-timeline.json");
    fs::write(&typo_input, serde_json::to_vec(&bad).unwrap()).unwrap();
    assert!(!compile(&typo_input, &typo_output).status.success());
    assert!(!typo_output.exists());
    assert!(!root.join("typo-kind-timeline.json.scene-000.json").exists());
    bad = recipe.clone();
    bad["scenes"][1]["transition"]["accent"] = json!("#xyz123");
    let bad_input = root.join("bad.json");
    let bad_out = root.join("bad-timeline.json");
    fs::write(&bad_input, serde_json::to_vec(&bad).unwrap()).unwrap();
    let result = compile(&bad_input, &bad_out);
    assert!(!result.status.success());
    assert!(!bad_out.exists());
    assert!(!root.join("bad-timeline.json.scene-000.json").exists());
    let bad_preview = root.join("invalid.png");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["transition-preview", "--from-scene"])
        .arg(&paths[0])
        .args(["--from-frame", "0", "--to-scene"])
        .arg(&paths[1])
        .args([
            "--to-frame",
            "0",
            "--progress",
            "0.5",
            "--accent",
            "oops",
            "--backend",
            "cpu",
            "--output",
        ])
        .arg(&bad_preview)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(!bad_preview.exists());
    if std::env::var_os("RVE_VERIFY_ACCENT_VIDEO").is_none() {
        return;
    }
    let backend = if std::env::var_os("RVE_VERIFY_TRANSITION_GPU").is_some() {
        "gpu"
    } else {
        "cpu"
    };
    let output = root.join("output.mp4");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("transition-render")
        .args(["--video-codec", "av1"])
        .arg(root.join("default-v4.json"))
        .args(["--backend", backend, "--quantizer", "20", "--output"])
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
    let decoded = verified_output.rgb;
    let stride = 64 * 32 * 3;
    assert_eq!(decoded.len(), stride * 43);
    for (frame, expected) in [
        (6, &first),
        (11, &second),
        (16, &third),
        (21, &fourth),
        (26, &fifth),
        (31, &sixth),
        (36, &seventh),
    ] {
        let data = &decoded[frame * stride..(frame + 1) * stride];
        let mae = data
            .chunks_exact(3)
            .zip(expected.rgba.chunks_exact(4))
            .map(|(a, b)| (0..3).map(|c| f64::from(a[c].abs_diff(b[c]))).sum::<f64>())
            .sum::<f64>()
            / stride as f64;
        assert!(mae < 20.0, "frame {frame} decoded RGB MAE {mae}");
    }
    let audio = verified_output.samples;
    let samples = audio;
    assert_eq!(samples.len(), 43 * 1600);
    assert!(samples.iter().all(|v| v.abs_diff(8192) <= 1));
    let probe = verified_output.pts.clone();
    let times = probe;
    assert_eq!(times.len(), 43);
    for (index, time) in times.iter().enumerate() {
        assert!((time - index as f64 / 30.0).abs() < 0.000001);
    }
}
