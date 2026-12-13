//! Validate fitted-image gradient coordinates and actual CPU rendering.
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

fn linear(value: u8) -> f64 {
    let v = f64::from(value) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

#[test]
fn fitted_gradient_coordinates_and_pixels_match_independent_reference() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = base
        .join(".tmp")
        .join(format!("fit-gradient-{}-{unique}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    // Reuse existing assets; all rendered frames remain in memory.
    fs::copy(
        base.join("examples/native3d-textured/pattern.png"),
        root.join("source.png"),
    )
    .unwrap();
    fs::copy(
        base.join("examples/collage-cutout/assets/fonts/NotoSans-Regular.ttf"),
        root.join("font.ttf"),
    )
    .unwrap();
    let input_path = root.join("motion.json");
    let output = root.join("painted.json");
    let mut source = json!({
      "format_version":1,"name":"fit gradient","width":80,"height":60,
      "fps":{"numerator":30,"denominator":1},"background":"#101010",
      "theme":{"text":"#ffffff","accent":"#ffb76b","muted":"#888888"},
      "font":{"path":"font.ttf","family":"Noto Sans"},
      "assets":[{"id":"photo","kind":"png","path":"source.png"}],
      "scenes":[{"id":"one","duration_frames":30,"elements":[{"id":"image","kind":"image","asset":"photo",
        "x":10,"y":10,"width":40.5,"height":20.25,"fit":"cover","start_frame":0,"end_frame":25,
        "animate":[{"property":"x","from":10,"to":18,"start_frame":0,"end_frame":10,"easing":"linear"}],
        "gradient":{"type":"linear","start":[0,0],"end":[40,20],"stops":[{"offset":0,"color":"#ffffff"},{"offset":1,"color":"#3366cc"}]}}]}]
    });
    fs::write(&input_path, serde_json::to_vec(&source).unwrap()).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(args)
            .output()
            .unwrap()
    };
    let result = run(&[
        "motion",
        "compile",
        input_path.to_str().unwrap(),
        "--output",
        output.to_str().unwrap(),
    ]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let value: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
    let scene = rve_scene::parse_scene_bytes(&fs::read(&output).unwrap()).unwrap();
    assert_eq!(scene.layers[0].evaluated_transform(10).x, 18.0);
    assert!(scene.evaluate_tree(25).unwrap().layers.is_empty());
    let gradient = &value["layers"][0]["gradient"];
    let a = [
        gradient["start"][0].as_f64().unwrap(),
        gradient["start"][1].as_f64().unwrap(),
    ];
    let b = [
        gradient["end"][0].as_f64().unwrap(),
        gradient["end"][1].as_f64().unwrap(),
    ];
    let d = [b[0] - a[0], b[1] - a[1]];
    let projection =
        |p: [f64; 2]| ((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / (d[0] * d[0] + d[1] * d[1]);
    let sx = 41.0 / 40.5;
    let sy = 21.0 / 20.25;
    for [x, y] in [[3.0, 2.0], [12.0, 15.0], [35.0, 6.0], [30.0, 18.0]] {
        let expected = (x * 40.0 + y * 20.0) / 2000.0;
        assert!((projection([x * sx, y * sy]) - expected).abs() < 1e-12);
    }
    source["scenes"][0]["elements"][0]
        .as_object_mut()
        .unwrap()
        .remove("gradient");
    fs::write(&input_path, serde_json::to_vec(&source).unwrap()).unwrap();
    let plain = root.join("plain.json");
    let result = run(&[
        "motion",
        "compile",
        input_path.to_str().unwrap(),
        "--output",
        plain.to_str().unwrap(),
    ]);
    assert!(result.status.success());
    let render = |path: &Path| {
        let project = rve_project::Project::open(path).unwrap();
        rve_render::Renderer::new_with_inputs(
            &project.scene,
            project.render_inputs.clone(),
            rve_render::Backend::Cpu,
        )
        .unwrap()
        .render(&project.scene, 0)
        .unwrap()
    };
    let actual = render(&output);
    let original = render(&plain);
    for (x, y) in [(15, 14), (25, 18), (37, 22), (46, 26)] {
        let t = (((x as f64 + 0.5 - 10.0) * 40.0 + (y as f64 + 0.5 - 10.0) * 20.0) / 2000.0)
            .clamp(0.0, 1.0);
        for (c, stop) in [51, 102, 204].into_iter().enumerate() {
            let i = (y * 80 + x) * 4 + c;
            let expected = linear(original.rgba[i]) * ((1.0 - t) + t * linear(stop));
            assert!(
                (linear(actual.rgba[i]) - expected).abs() < 0.015,
                "pixel {x},{y}, channel {c}"
            );
        }
    }
    #[cfg(feature = "gpu")]
    if std::env::var_os("RVE_VERIFY_FIT_GRADIENT_GPU").is_some() {
        // Compare the complete rendered frame with a real GPU, not a CPU fallback.
        let project = rve_project::Project::open(&output).unwrap();
        let mut gpu = rve_render::Renderer::new_with_inputs(
            &project.scene,
            project.render_inputs.clone(),
            rve_render::Backend::Gpu,
        )
        .unwrap();
        eprintln!(
            "GPU adapter: {}",
            gpu.gpu_adapter_info().unwrap_or("unreported")
        );
        let gpu_frame = gpu.render(&project.scene, 0).unwrap();
        let max = actual
            .rgba
            .iter()
            .zip(&gpu_frame.rgba)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        eprintln!("fit gradient CPU/GPU maximum channel delta: {max}");
        assert!(max <= 3, "CPU/GPU maximum channel difference: {max}");
    }
    // The same authored box must retain the same paint coordinates for every
    // clipped fit mode, independent of whether its source is PNG or SVG.
    fs::copy(
        base.join("examples/vector-original.svg"),
        root.join("source.svg"),
    )
    .unwrap();
    for (kind, asset_kind, path, fit) in [
        ("image", "png", "source.png", "contain"),
        ("image", "png", "source.png", "none"),
        ("image", "png", "source.png", "scale-down"),
        ("svg", "svg", "source.svg", "fill"),
        ("svg", "svg", "source.svg", "contain"),
        ("svg", "svg", "source.svg", "cover"),
        ("svg", "svg", "source.svg", "none"),
        ("svg", "svg", "source.svg", "scale-down"),
    ] {
        let mut variant = source.clone();
        variant["assets"][0]["kind"] = json!(asset_kind);
        variant["assets"][0]["path"] = json!(path);
        variant["scenes"][0]["elements"][0]["kind"] = json!(kind);
        variant["scenes"][0]["elements"][0]["fit"] = json!(fit);
        variant["scenes"][0]["elements"][0]["gradient"] = json!({"type":"linear","start":[0,0],"end":[40,20],"stops":[{"offset":0,"color":"#ffffff"},{"offset":1,"color":"#3366cc"}]});
        fs::write(&input_path, serde_json::to_vec(&variant).unwrap()).unwrap();
        let path = root.join(format!("variant-{kind}-{fit}.json"));
        let result = run(&[
            "motion",
            "compile",
            input_path.to_str().unwrap(),
            "--output",
            path.to_str().unwrap(),
        ]);
        assert!(
            result.status.success(),
            "{kind} {fit}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let bytes = fs::read(path).unwrap();
        rve_scene::parse_scene_bytes(&bytes)
            .unwrap()
            .validate()
            .unwrap();
        let document: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(&document["layers"][0]["gradient"], gradient);
    }
    // Unequal fractional axes now use a clipped child with a uniform parent scale.
    source["scenes"][0]["elements"][0]["gradient"] = json!({"type":"radial","center":[10,10],"radius":10,"stops":[{"offset":0,"color":"#ffffff"},{"offset":1,"color":"#000000"}]});
    fs::write(&input_path, serde_json::to_vec(&source).unwrap()).unwrap();
    let unequal = root.join("unequal-radial.json");
    let result = run(&[
        "motion",
        "compile",
        input_path.to_str().unwrap(),
        "--output",
        unequal.to_str().unwrap(),
    ]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let unequal: Value = serde_json::from_slice(&fs::read(unequal).unwrap()).unwrap();
    assert_eq!(
        unequal["layers"][0]["gradient"]["radius"].as_f64(),
        Some(10.0)
    );
    assert!(unequal["compositions"][0]["layers"][0]["mask"].is_object());
    // Malformed radial geometry is still rejected before publishing output.
    source["scenes"][0]["elements"][0]["gradient"]["radius"] = json!(0);
    fs::write(&input_path, serde_json::to_vec(&source).unwrap()).unwrap();
    let invalid = root.join("invalid-radial.json");
    assert!(
        !run(&[
            "motion",
            "compile",
            input_path.to_str().unwrap(),
            "--output",
            invalid.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert!(!invalid.exists());
    source["scenes"][0]["elements"][0]["gradient"]["radius"] = json!(10);
    source["scenes"][0]["elements"][0]["height"] = json!(40.5);
    fs::write(&input_path, serde_json::to_vec(&source).unwrap()).unwrap();
    let radial = root.join("radial.json");
    let result = run(&[
        "motion",
        "compile",
        input_path.to_str().unwrap(),
        "--output",
        radial.to_str().unwrap(),
    ]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let value: Value = serde_json::from_slice(&fs::read(&radial).unwrap()).unwrap();
    let g = &value["layers"][0]["gradient"];
    assert!((g["center"][0].as_f64().unwrap() - 10.0 * sx).abs() < 1e-10);
    assert!((g["radius"].as_f64().unwrap() - 10.0 * sx).abs() < 1e-10);
    source["scenes"][0]["elements"][0]
        .as_object_mut()
        .unwrap()
        .remove("gradient");
    fs::write(&input_path, serde_json::to_vec(&source).unwrap()).unwrap();
    let radial_plain = root.join("radial-plain.json");
    let result = run(&[
        "motion",
        "compile",
        input_path.to_str().unwrap(),
        "--output",
        radial_plain.to_str().unwrap(),
    ]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let actual = render(&radial);
    let plain = render(&radial_plain);
    // The independently computed circular distance is in the authored box.
    for (x, y) in [(21, 21), (26, 20), (12, 14)] {
        let dx = x as f64 + 0.5 - 20.0;
        let dy = y as f64 + 0.5 - 20.0;
        let t = (dx.hypot(dy) / 10.0).clamp(0.0, 1.0);
        for c in 0..3 {
            let i = (y * 80 + x) * 4 + c;
            let expected = linear(plain.rgba[i]) * (1.0 - t);
            assert!(
                (linear(actual.rgba[i]) - expected).abs() < 0.015,
                "radial pixel {x},{y}, channel {c}"
            );
        }
    }
}
