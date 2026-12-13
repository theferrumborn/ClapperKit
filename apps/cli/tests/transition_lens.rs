//! Exercise the native lens from motion recipe through preview and AV1/PCM export.
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn lens_motion_preview_and_export() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = base.join(".tmp").join(format!(
        "lens-{}-{}",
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
    let samples = 24_000_u32;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + samples * 2).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&48000_u32.to_le_bytes());
    wav.extend_from_slice(&96000_u32.to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(samples * 2).to_le_bytes());
    for _ in 0..samples {
        wav.extend_from_slice(&16384_i16.to_le_bytes());
    }
    fs::write(root.join("tone.wav"), wav).unwrap();
    let recipe = json!({"format_version":1,"name":"lens","width":32,"height":24,"fps":{"numerator":30,"denominator":1},"background":"#102030",
      "theme":{"text":"#ffffff","accent":"#ffffff","muted":"#ffffff"},"font":{"path":"font.ttf","family":"Noto Sans"},
      "audio_timeline":{"sample_rate":48000,"channels":1,"assets":[{"id":"tone","path":"tone.wav"}],
        "tracks":[{"id":"track","asset":"tone","start_frame":0,"end_frame":12,"channel_map":[[1]]}],"word_cues":[]},
      "scenes":[{"id":"a","duration_frames":8,"elements":[{"id":"a1","kind":"rect","x":4,"y":4,"width":12,"height":12,"color":"#ff3010"}]},
        {"id":"b","duration_frames":8,"transition":{"kind":"gravitational-lens","frames":4,"ease":"none"},"elements":[{"id":"b1","kind":"rect","x":14,"y":7,"width":12,"height":12,"color":"#20a0ff"}]}]});
    let input = root.join("motion.json");
    let timeline = root.join("timeline.json");
    fs::write(&input, serde_json::to_vec(&recipe).unwrap()).unwrap();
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
    let manifest: Value = serde_json::from_slice(&fs::read(&timeline).unwrap()).unwrap();
    assert_eq!(
        manifest["scenes"][1]["transition"]["shader"],
        "gravitational-lens"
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
    let expected =
        rve_render::gravitational_lens_reference(&render(0, 6), &render(1, 2), 0.5).unwrap();
    let preview = |output: &Path, backend: &str| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("transition-timeline-preview")
            .arg(&timeline)
            .args(["--frame", "6", "--backend", backend, "--output"])
            .arg(output)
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
    let cpu = rve_graphics::rasterize_png(&fs::read(cpu).unwrap(), &Default::default()).unwrap();
    assert_eq!(cpu.rgba, expected.rgba);
    let direct = root.join("direct.png");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["transition-preview", "--from-scene"])
        .arg(&paths[0])
        .args(["--from-frame", "6", "--to-scene"])
        .arg(&paths[1])
        .args([
            "--to-frame",
            "2",
            "--progress",
            "0.5",
            "--shader",
            "gravitational-lens",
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
        rve_graphics::rasterize_png(&fs::read(direct).unwrap(), &Default::default())
            .unwrap()
            .rgba,
        expected.rgba
    );
    for version in [1, 2] {
        let document = json!({"version":version,
            "from":{"scene":manifest["scenes"][0]["scene"],"start_frame":0,"duration_frames":8},
            "to":{"scene":manifest["scenes"][1]["scene"],"start_frame":0,"duration_frames":8},
            "transition_frames":4,"shader":"gravitational-lens","ease":"none"});
        let legacy = root.join(format!("legacy-{version}.json"));
        fs::write(&legacy, serde_json::to_vec(&document).unwrap()).unwrap();
        let image = root.join(format!("legacy-{version}.png"));
        let result = Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("transition-timeline-preview")
            .arg(&legacy)
            .args(["--frame", "6", "--backend", "cpu", "--output"])
            .arg(&image)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let actual =
            rve_graphics::rasterize_png(&fs::read(image).unwrap(), &Default::default()).unwrap();
        assert_eq!(actual.rgba, expected.rgba);
    }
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
            gpu.rgba
                .iter()
                .zip(&expected.rgba)
                .all(|(a, b)| a.abs_diff(*b) <= 2)
        );
        "gpu"
    } else {
        "cpu"
    };
    if std::env::var_os("RVE_VERIFY_LENS_VIDEO").is_none() {
        return;
    }
    let output = root.join("output.mp4");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("transition-render")
        .args(["--video-codec", "av1"])
        .arg(&timeline)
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
    let stride = 32 * 24 * 3;
    assert_eq!(decoded.len(), stride * 12);
    let frame = &decoded[6 * stride..7 * stride];
    let error: f64 = frame
        .chunks_exact(3)
        .zip(expected.rgba.chunks_exact(4))
        .map(|(a, b)| (0..3).map(|c| f64::from(a[c].abs_diff(b[c]))).sum::<f64>())
        .sum::<f64>()
        / (stride as f64);
    assert!(error < 20.0, "decoded RGB mean absolute error {error}");
    let audio = verified_output.samples;
    let audio = audio;
    assert_eq!(audio.len(), 12 * 1600);
    assert!(audio.iter().all(|v| v.abs_diff(16384) <= 1));
    let probe = verified_output.pts.clone();
    let times = probe;
    assert_eq!(times.len(), 12);
    for (i, t) in times.iter().enumerate() {
        assert!((t - i as f64 / 30.0).abs() < 0.000001);
    }
}
