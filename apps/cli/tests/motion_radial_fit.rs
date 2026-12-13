//! Verify fractional radial paint, clipping and motion with real CPU/GPU renderers.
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
fn radial_gradient_survives_unequal_fractional_fit_and_movement() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = base
        .join(".tmp")
        .join(format!("radial-fit-{}-{unique}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    // Reuse checked-in assets; frames are evaluated only in memory.
    fs::copy(
        base.join("examples/native3d-textured/pattern.png"),
        root.join("source.png"),
    )
    .unwrap();
    fs::copy(
        base.join("examples/vector-original.svg"),
        root.join("source.svg"),
    )
    .unwrap();
    fs::copy(
        base.join("examples/collage-cutout/assets/fonts/NotoSans-Regular.ttf"),
        root.join("font.ttf"),
    )
    .unwrap();
    let input = root.join("motion.json");
    let output = root.join("scene.json");
    let mut source = json!({
      "format_version":1,"name":"radial fit","width":80,"height":60,
      "fps":{"numerator":30,"denominator":1},"background":"#101010",
      "theme":{"text":"#ffffff","accent":"#ffb76b","muted":"#888888"},
      "font":{"path":"font.ttf","family":"Noto Sans"},
      "assets":[{"id":"photo","kind":"png","path":"source.png"}],
      "scenes":[{"id":"one","duration_frames":30,"elements":[{"id":"image","kind":"image","asset":"photo",
        "x":10,"y":10,"width":40.5,"height":20.25,"fit":"cover","start_frame":0,"end_frame":25,
        "animate":[{"property":"x","from":10,"to":18,"start_frame":0,"end_frame":10,"easing":"linear"}],
        "gradient":{"type":"radial","center":[20,10],"radius":15,"stops":[{"offset":0,"color":"#ffffff"},{"offset":1,"color":"#3366cc"}]}}]}]
    });
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(args)
            .output()
            .unwrap()
    };
    fs::write(&input, serde_json::to_vec(&source).unwrap()).unwrap();
    let result = run(&[
        "motion",
        "compile",
        input.to_str().unwrap(),
        "--output",
        output.to_str().unwrap(),
    ]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let document: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
    assert_eq!(
        document["layers"][0]["gradient"]["center"],
        json!([20.0, 10.0])
    );
    assert_eq!(
        document["layers"][0]["gradient"]["radius"].as_f64(),
        Some(15.0)
    );
    assert_eq!(
        document["layers"][0]["transform"]["scale_x"].as_f64(),
        Some(1.0)
    );
    assert_eq!(
        document["layers"][0]["transform"]["scale_y"].as_f64(),
        Some(1.0)
    );
    assert!(document["compositions"][0]["layers"][0]["mask"].is_object());
    let project = rve_project::Project::open(&output).unwrap();
    let mut renderer = rve_render::Renderer::new_with_inputs(
        &project.scene,
        project.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap();
    let actual = renderer.render(&project.scene, 0).unwrap();
    let moved = renderer.render(&project.scene, 10).unwrap();
    assert_eq!(
        &actual.rgba[(15 * 80 + 25) * 4..(15 * 80 + 26) * 4],
        &moved.rgba[(15 * 80 + 33) * 4..(15 * 80 + 34) * 4]
    );
    let bg = &actual.rgba[0..4];
    for (x, y) in [(8, 15), (52, 15), (20, 8), (20, 32)] {
        assert_eq!(&actual.rgba[(y * 80 + x) * 4..(y * 80 + x + 1) * 4], bg);
    }
    #[cfg(feature = "gpu")]
    if std::env::var_os("RVE_VERIFY_RADIAL_FIT_GPU").is_some() {
        // Compare the full frame on an actual adapter, without a CPU fallback.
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
        let frame = gpu.render(&project.scene, 0).unwrap();
        let max = actual
            .rgba
            .iter()
            .zip(&frame.rgba)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        eprintln!("radial fit CPU/GPU maximum channel delta: {max}");
        assert!(max <= 3, "CPU/GPU maximum channel difference: {max}");
    }
    source["scenes"][0]["elements"][0]["gradient"]["stops"][1]["color"] = json!("#ffffff");
    fs::write(&input, serde_json::to_vec(&source).unwrap()).unwrap();
    let control = root.join("control.json");
    let result = run(&[
        "motion",
        "compile",
        input.to_str().unwrap(),
        "--output",
        control.to_str().unwrap(),
    ]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let control_project = rve_project::Project::open(&control).unwrap();
    let plain = rve_render::Renderer::new_with_inputs(
        &control_project.scene,
        control_project.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap()
    .render(&control_project.scene, 0)
    .unwrap();
    for (x, y) in [(16, 14), (25, 15), (34, 20), (43, 26)] {
        let dx = x as f64 + 0.5 - 30.0;
        let dy = y as f64 + 0.5 - 20.0;
        let t = (dx.hypot(dy) / 15.0).clamp(0.0, 1.0);
        for (c, stop) in [51, 102, 204].into_iter().enumerate() {
            let i = (y * 80 + x) * 4 + c;
            let expected = linear(plain.rgba[i]) * ((1.0 - t) + t * linear(stop));
            assert!(
                (linear(actual.rgba[i]) - expected).abs() < 0.015,
                "radial pixel {x},{y} channel {c}"
            );
        }
    }
    // Quantify the sampling change against the old unpainted fitted path;
    // this is an observation, not a claim that the two paths are pixel-identical.
    let mut legacy = source.clone();
    legacy["scenes"][0]["elements"][0]
        .as_object_mut()
        .unwrap()
        .remove("gradient");
    fs::write(&input, serde_json::to_vec(&legacy).unwrap()).unwrap();
    let old_scene = root.join("old-fit.json");
    let result = run(&[
        "motion",
        "compile",
        input.to_str().unwrap(),
        "--output",
        old_scene.to_str().unwrap(),
    ]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let old_project = rve_project::Project::open(&old_scene).unwrap();
    let old = rve_render::Renderer::new_with_inputs(
        &old_project.scene,
        old_project.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap()
    .render(&old_project.scene, 0)
    .unwrap();
    // Independent Scene18 reference: direct image placement plus a root-space
    // rectangular mask, with no nested fitted composition or gradient.
    let mut reference = document.clone();
    reference.as_object_mut().unwrap().remove("compositions");
    let ref_layer = &mut reference["layers"][0];
    ref_layer.as_object_mut().unwrap().remove("gradient");
    ref_layer["content"] = json!({"type":"image","asset":"photo","width":40.5,"height":40.5});
    ref_layer["transform"] = json!({"x":10.0,"y":-0.125,"scale_x":1.0,"scale_y":1.0,"rotation_degrees":0.0,"opacity":1.0});
    ref_layer["animations"] = json!([]);
    ref_layer["mask"] = json!({"content":{"type":"rect","width":40.5,"height":20.25},"transform":{"x":10.0,"y":10.0}});
    let reference_path = root.join("direct-reference.json");
    fs::write(&reference_path, serde_json::to_vec(&reference).unwrap()).unwrap();
    let reference_project = rve_project::Project::open(&reference_path).unwrap();
    let reference_frame = rve_render::Renderer::new_with_inputs(
        &reference_project.scene,
        reference_project.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap()
    .render(&reference_project.scene, 0)
    .unwrap();
    let mut new_sum = 0u64;
    let mut old_sum = 0u64;
    let mut new_max = 0u8;
    let mut old_max = 0u8;
    for ((new, old), reference) in plain.rgba.iter().zip(&old.rgba).zip(&reference_frame.rgba) {
        let nd = new.abs_diff(*reference);
        let od = old.abs_diff(*reference);
        new_sum += u64::from(nd);
        old_sum += u64::from(od);
        new_max = new_max.max(nd);
        old_max = old_max.max(od);
    }
    eprintln!(
        "direct-reference new_mean={:.5} old_mean={:.5} new_max={new_max} old_max={old_max}",
        new_sum as f64 / (80.0 * 60.0 * 4.0),
        old_sum as f64 / (80.0 * 60.0 * 4.0)
    );
    assert_eq!(
        plain.rgba, reference_frame.rgba,
        "selected masked fit must match the direct Scene18 reference"
    );
    // Compare semi-transparent PNG and gradient alpha against a direct masked
    // image reference; this exercises premultiplied color and coverage too.
    fs::copy(
        base.join("examples/collage-cutout/assets/cutout-a.png"),
        root.join("alpha.png"),
    )
    .unwrap();
    let mut alpha_source = source.clone();
    alpha_source["background"] = json!([0, 0, 0, 0]);
    alpha_source["assets"][0]["path"] = json!("alpha.png");
    alpha_source["scenes"][0]["elements"][0]["gradient"]["stops"][1]["color"] =
        json!([0.2, 0.4, 0.8, 0.5]);
    fs::write(&input, serde_json::to_vec(&alpha_source).unwrap()).unwrap();
    let alpha_path = root.join("alpha.json");
    let result = run(&[
        "motion",
        "compile",
        input.to_str().unwrap(),
        "--output",
        alpha_path.to_str().unwrap(),
    ]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let alpha_project = rve_project::Project::open(&alpha_path).unwrap();
    let alpha_frame = rve_render::Renderer::new_with_inputs(
        &alpha_project.scene,
        alpha_project.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap()
    .render(&alpha_project.scene, 0)
    .unwrap();
    let mut alpha_reference: Value =
        serde_json::from_slice(&fs::read(&alpha_path).unwrap()).unwrap();
    alpha_reference
        .as_object_mut()
        .unwrap()
        .remove("compositions");
    let alpha_layer = &mut alpha_reference["layers"][0];
    alpha_layer["content"] = json!({"type":"image","asset":"photo","width":40.5,"height":40.5});
    alpha_layer["transform"] = json!({"x":10.0,"y":-0.125,"scale_x":1.0,"scale_y":1.0,"rotation_degrees":0.0,"opacity":1.0});
    alpha_layer["animations"] = json!([]);
    alpha_layer["gradient"]["center"] = json!([20.0, 20.125]);
    alpha_layer["mask"] = json!({"content":{"type":"rect","width":40.5,"height":20.25},"transform":{"x":10.0,"y":10.0}});
    let alpha_reference_path = root.join("alpha-reference.json");
    fs::write(
        &alpha_reference_path,
        serde_json::to_vec(&alpha_reference).unwrap(),
    )
    .unwrap();
    let alpha_ref_project = rve_project::Project::open(&alpha_reference_path).unwrap();
    let alpha_ref = rve_render::Renderer::new_with_inputs(
        &alpha_ref_project.scene,
        alpha_ref_project.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap()
    .render(&alpha_ref_project.scene, 0)
    .unwrap();
    assert!(
        alpha_frame
            .rgba
            .chunks_exact(4)
            .any(|p| p[3] > 0 && p[3] < 255)
    );
    let mut max_alpha = 0u8;
    let mut max_visible = 0u8;
    let mut max_hidden = 0u8;
    let mut max_premult = 0.0f64;
    for (a, b) in alpha_frame
        .rgba
        .chunks_exact(4)
        .zip(alpha_ref.rgba.chunks_exact(4))
    {
        max_alpha = max_alpha.max(a[3].abs_diff(b[3]));
        for c in 0..3 {
            let delta = a[c].abs_diff(b[c]);
            if a[3] == 0 && b[3] == 0 {
                max_hidden = max_hidden.max(delta);
            } else {
                max_visible = max_visible.max(delta);
            }
            max_premult = max_premult.max(
                (linear(a[c]) * f64::from(a[3]) / 255.0 - linear(b[c]) * f64::from(b[3]) / 255.0)
                    .abs(),
            );
        }
    }
    // Straight RGB at quantized alpha zero is hidden, so report it separately;
    // alpha and every visible/premultiplied component remain strictly compared.
    eprintln!(
        "transparent direct-reference alpha={max_alpha} visible_rgb={max_visible} hidden_rgb={max_hidden} premult={max_premult:.9}"
    );
    assert_eq!(max_alpha, 0, "transparent alpha must match");
    assert_eq!(max_visible, 0, "all nonzero-alpha RGB must match");
    assert_eq!(max_premult, 0.0, "premultiplied colors must match");
    #[cfg(feature = "gpu")]
    if std::env::var_os("RVE_VERIFY_RADIAL_FIT_GPU").is_some() {
        let mut gpu = rve_render::Renderer::new_with_inputs(
            &alpha_project.scene,
            alpha_project.render_inputs.clone(),
            rve_render::Backend::Gpu,
        )
        .unwrap();
        let gpu_frame = gpu.render(&alpha_project.scene, 0).unwrap();
        let mut alpha_difference = 0u8;
        let mut visible_difference = 0u8;
        let mut hidden_difference = 0u8;
        for (a, b) in alpha_frame
            .rgba
            .chunks_exact(4)
            .zip(gpu_frame.rgba.chunks_exact(4))
        {
            alpha_difference = alpha_difference.max(a[3].abs_diff(b[3]));
            for c in 0..3 {
                let delta = a[c].abs_diff(b[c]);
                if a[3] == 0 && b[3] == 0 {
                    hidden_difference = hidden_difference.max(delta);
                } else {
                    visible_difference = visible_difference.max(delta);
                }
            }
        }
        eprintln!(
            "transparent CPU/GPU alpha={alpha_difference} visible_rgb={visible_difference} hidden_rgb={hidden_difference}"
        );
        assert!(
            alpha_difference <= 3 && visible_difference <= 3,
            "transparent CPU/GPU alpha {alpha_difference}, visible RGB {visible_difference}"
        );
    }
    let mut max_all = 0u8;
    let mut max_interior = 0u8;
    let mut sum = 0u64;
    for y in 0..60 {
        for x in 0..80 {
            for c in 0..4 {
                let i = (y * 80 + x) * 4 + c;
                let delta = plain.rgba[i].abs_diff(old.rgba[i]);
                max_all = max_all.max(delta);
                sum += u64::from(delta);
                if (12..49).contains(&x) && (12..29).contains(&y) {
                    max_interior = max_interior.max(delta);
                }
            }
        }
    }
    eprintln!(
        "mask-vs-previous fit max={max_all}, interior_max={max_interior}, mean={:.5}",
        sum as f64 / (80.0 * 60.0 * 4.0)
    );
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
        fs::write(&input, serde_json::to_vec(&variant).unwrap()).unwrap();
        let out = root.join(format!("{kind}-{fit}.json"));
        let result = run(&[
            "motion",
            "compile",
            input.to_str().unwrap(),
            "--output",
            out.to_str().unwrap(),
        ]);
        assert!(
            result.status.success(),
            "{kind} {fit}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let scene = rve_scene::parse_scene_bytes(&fs::read(out).unwrap()).unwrap();
        scene.validate().unwrap();
    }
}
