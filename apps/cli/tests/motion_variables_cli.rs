//! Exercise CLI-only motion variables through real compilation and current scene validation.
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn motion_image_fit_clips_and_centers_real_cpu_pixels() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = base
        .join(".tmp")
        .join(format!("motion-fit-pixels-{}-{unique}", std::process::id()));
    fs::create_dir_all(root.join("assets")).unwrap();
    // This opaque square is an existing checked-in source, not a generated image.
    fs::copy(
        base.join("examples/native3d-textured/pattern.png"),
        root.join("assets/pattern.png"),
    )
    .unwrap();
    fs::copy(
        base.join("examples/collage-cutout/assets/fonts/NotoSans-Regular.ttf"),
        root.join("assets/font.ttf"),
    )
    .unwrap();
    let mut input = json!({
        "format_version":1,"name":"fit pixels","width":80,"height":60,
        "fps":{"numerator":30,"denominator":1},"background":"#101010",
        "theme":{"text":"#ffffff","accent":"#ffb76b","muted":"#888888"},
        "font":{"path":"assets/font.ttf","family":"Noto Sans"},
        "assets":[{"id":"photo","kind":"png","path":"assets/pattern.png"}],
        "scenes":[{"id":"one","duration_frames":2,"elements":[
          {"id":"picture","kind":"image","asset":"photo","fit":"contain","x":10,"y":20,"width":40,"height":20}]}]
    });
    let path = root.join("motion.json");
    for fit in ["contain", "cover"] {
        input["scenes"][0]["elements"][0]["fit"] = json!(fit);
        fs::write(&path, serde_json::to_vec(&input).unwrap()).unwrap();
        let output = root.join(format!("{fit}.json"));
        let result = run(&[
            "motion",
            "compile",
            path.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let project = rve_project::Project::open(&output).unwrap();
        let mut renderer = rve_render::Renderer::new_with_inputs(
            &project.scene,
            project.render_inputs.clone(),
            rve_render::Backend::Cpu,
        )
        .unwrap();
        let frame = renderer.render(&project.scene, 0).unwrap();
        let pixel = |x: usize, y: usize| &frame.rgba[(y * 80 + x) * 4..(y * 80 + x + 1) * 4];
        let background = pixel(0, 0);
        // A square contained in a 40x20 box leaves 10 pixels on each side;
        // cover fills that gap and clips the overflow to the authored box.
        assert_ne!(pixel(30, 30), background, "{fit} center");
        assert_eq!(pixel(5, 30), background, "{fit} left outside");
        assert_eq!(pixel(55, 30), background, "{fit} right outside");
        assert_eq!(pixel(30, 15), background, "{fit} top outside");
        assert_eq!(pixel(30, 45), background, "{fit} bottom outside");
        if fit == "contain" {
            assert_eq!(pixel(15, 30), background);
        } else {
            assert_ne!(pixel(15, 30), background);
        }
    }
}

#[test]
fn image_fit_variables_compile_to_clipped_animated_compositions() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = base
        .join(".tmp")
        .join(format!("motion-fit-{}-{unique}", std::process::id()));
    fs::create_dir_all(root.join("assets")).unwrap();
    // Use a checked-in PNG instead of synthesizing visual assets.
    fs::copy(
        base.join("examples/collage-cutout/assets/cutout-a.png"),
        root.join("assets/a.png"),
    )
    .unwrap();
    fs::copy(
        base.join("examples/collage-cutout/assets/fonts/NotoSans-Regular.ttf"),
        root.join("assets/font.ttf"),
    )
    .unwrap();
    let input = root.join("motion.json");
    fs::write(&input, serde_json::to_vec(&json!({
        "format_version":1,"name":"fit","width":320,"height":180,
        "fps":{"numerator":30,"denominator":1},"background":"#101010",
        "theme":{"text":"#ffffff","accent":"#ffb76b","muted":"#888888"},
        "font":{"path":"assets/font.ttf","family":"Noto Sans"},
        "assets":[{"id":"photo","kind":"png","path":"assets/a.png"}],
        "variables":[{"id":"picture","type":"image","default":{"url":"assets/a.png","fit":"cover"}}],
        "bindings":[{"pointer":"/assets/0/path","variable":"picture","field":"url"},
          {"pointer":"/scenes/0/elements/0/fit","variable":"picture","field":"fit"}],
        "scenes":[{"id":"one","duration_frames":30,"elements":[
          {"id":"visual","kind":"image","asset":"photo","fit":"fill","x":10,"y":20,"width":120.5,"height":60.25,
           "animate":[{"property":"scale_x","from":1,"to":2,"start_frame":0,"end_frame":20,"easing":"linear"}]}]}]
    })).unwrap()).unwrap();
    for fit in ["contain", "cover", "none", "scale-down", "fill"] {
        let vars = root.join(format!("{fit}.json"));
        let output = root.join(format!("scene-{fit}.json"));
        fs::write(
            &vars,
            serde_json::to_vec(&json!({"picture":{"url":"assets/a.png","fit":fit}})).unwrap(),
        )
        .unwrap();
        let args = [
            "motion",
            "compile",
            input.to_str().unwrap(),
            "--variables",
            vars.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ];
        let result = run(&args);
        assert!(
            result.status.success(),
            "{fit}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let bytes = fs::read(&output).unwrap();
        let scene = rve_scene::parse_scene_bytes(&bytes).unwrap();
        scene.validate().unwrap();
        let document: Value = serde_json::from_slice(&bytes).unwrap();
        if fit == "fill" {
            assert_eq!(document["layers"][0]["content"]["type"], "image");
        } else {
            assert_eq!(document["layers"][0]["content"]["type"], "composition");
            assert_eq!(document["compositions"][0]["width"], 121);
            assert_eq!(document["compositions"][0]["height"], 61);
            let correction = 120.5 / 121.0;
            let keys = &document["layers"][0]["animations"][0]["keyframes"];
            assert!((keys[0]["value"].as_f64().unwrap() - correction).abs() < 1e-6);
            assert!((keys[1]["value"].as_f64().unwrap() - 2.0 * correction).abs() < 1e-6);
            if fit == "cover" {
                // Exercise the actual nested compositor at two animation times in memory.
                let project = rve_project::Project::open(&output).unwrap();
                let mut renderer = rve_render::Renderer::new_with_inputs(
                    &project.scene,
                    project.render_inputs.clone(),
                    rve_render::Backend::Cpu,
                )
                .unwrap();
                let first = renderer.render(&project.scene, 0).unwrap();
                let later = renderer.render(&project.scene, 20).unwrap();
                assert_ne!(
                    first.rgba, later.rgba,
                    "animated fit must visibly change the frame"
                );
                let background = &first.rgba[0..4];
                assert_eq!(
                    &first.rgba[(20 * 320 + 5) * 4..(20 * 320 + 6) * 4],
                    background
                );
                #[cfg(feature = "gpu")]
                if std::env::var_os("RVE_VERIFY_MOTION_FIT_GPU").is_some() {
                    // The optional check uses an actual adapter, never a CPU fallback.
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
                    for (frame, cpu) in [(0, &first), (20, &later)] {
                        let actual = gpu.render(&project.scene, frame).unwrap();
                        let max = cpu
                            .rgba
                            .iter()
                            .zip(&actual.rgba)
                            .map(|(a, b)| a.abs_diff(*b))
                            .max()
                            .unwrap();
                        eprintln!("motion fit frame {frame} max channel delta: {max}");
                        assert!(max <= 3, "CPU/GPU maximum channel difference {max}");
                    }
                }
                assert_eq!(
                    &first.rgba[(20 * 320 + 150) * 4..(20 * 320 + 151) * 4],
                    background
                );
            }
        }
        let inspected = run(&[
            "motion",
            "inspect",
            input.to_str().unwrap(),
            "--variables",
            vars.to_str().unwrap(),
        ]);
        assert!(
            inspected.status.success(),
            "{fit}: {}",
            String::from_utf8_lossy(&inspected.stderr)
        );
    }
    // Existing SVG assets exercise their separate aspect-preserving raster path.
    fs::copy(
        base.join("examples/vector-original.svg"),
        root.join("assets/art.svg"),
    )
    .unwrap();
    let mut svg_input: Value = serde_json::from_slice(&fs::read(&input).unwrap()).unwrap();
    svg_input.as_object_mut().unwrap().remove("variables");
    svg_input.as_object_mut().unwrap().remove("bindings");
    svg_input["assets"][0] = json!({"id":"photo","kind":"svg","path":"assets/art.svg"});
    svg_input["scenes"][0]["elements"][0]["kind"] = json!("svg");
    let svg_path = root.join("svg-motion.json");
    for fit in ["fill", "contain", "cover", "none", "scale-down"] {
        svg_input["scenes"][0]["elements"][0]["fit"] = json!(fit);
        fs::write(&svg_path, serde_json::to_vec(&svg_input).unwrap()).unwrap();
        let output = root.join(format!("svg-{fit}.json"));
        let result = run(&[
            "motion",
            "compile",
            svg_path.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ]);
        assert!(
            result.status.success(),
            "SVG {fit}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let project = rve_project::Project::open(&output).unwrap();
        let mut renderer = rve_render::Renderer::new_with_inputs(
            &project.scene,
            project.render_inputs.clone(),
            rve_render::Backend::Cpu,
        )
        .unwrap();
        let first = renderer.render(&project.scene, 0).unwrap();
        let later = renderer.render(&project.scene, 20).unwrap();
        assert_ne!(first.rgba, later.rgba, "SVG {fit} must visibly animate");
    }
}

#[test]
fn motion_variables_change_existing_scene_fields_and_reject_bad_overrides() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = base
        .join(".tmp")
        .join(format!("motion-vars-{}-{unique}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let input = root.join("motion.json");
    fs::write(
        &input,
        serde_json::to_vec(&json!({
            "format_version":1,"name":"Variables","width":320,"height":180,
            "fps":{"numerator":30,"denominator":1},"background":"#101010",
            "theme":{"text":"#ffffff","accent":"#ffb76b","muted":"#888888"},
            "font":{"path":"assets/font.ttf","family":"Test"},
            "variables":[{"id":"headline","type":"string","default":"Default"},
                         {"id":"x","type":"number","default":15}],
            "bindings":[{"pointer":"/scenes/0/elements/0/text","variable":"headline"},
                        {"pointer":"/scenes/0/elements/0/x","variable":"x"}],
            "scenes":[{"id":"one","duration_frames":30,"elements":[
                {"id":"title","kind":"text","text":"placeholder","x":0,"y":20,"size":18}
            ]}]
        }))
        .unwrap(),
    )
    .unwrap();
    for (i, title, x) in [(0, "Birinci", 17), (1, "İkinci", 81)] {
        let vars = root.join(format!("vars-{i}.json"));
        let output = root.join(format!("scene-{i}.json"));
        fs::write(
            &vars,
            serde_json::to_vec(&json!({"headline":title,"x":x})).unwrap(),
        )
        .unwrap();
        let inspected = run(&[
            "motion",
            "inspect",
            input.to_str().unwrap(),
            "--variables",
            vars.to_str().unwrap(),
        ]);
        assert!(
            inspected.status.success(),
            "{}",
            String::from_utf8_lossy(&inspected.stderr)
        );
        let result = run(&[
            "motion",
            "compile",
            input.to_str().unwrap(),
            "--variables",
            vars.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let bytes = fs::read(&output).unwrap();
        let scene = rve_scene::parse_scene_bytes(&bytes).unwrap();
        scene.validate().unwrap();
        let document: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(document["layers"][0]["content"]["text"], title);
        // Scene transforms are serialized as floats; compare their numeric value.
        assert_eq!(
            document["layers"][0]["transform"]["x"].as_f64(),
            Some(f64::from(x))
        );
    }
    // Invalid overrides must fail before publishing any scene output.
    let vars = root.join("invalid.json");
    let output = root.join("invalid-scene.json");
    fs::write(&vars, br#"{"x":"not-a-number"}"#).unwrap();
    let result = run(&[
        "motion",
        "compile",
        input.to_str().unwrap(),
        "--variables",
        vars.to_str().unwrap(),
        "--output",
        output.to_str().unwrap(),
    ]);
    assert!(!result.status.success());
    assert!(!output.exists());

    // Oversized input and FIFO handles must be rejected without publishing output.
    let oversized = root.join("oversized.json");
    fs::write(&oversized, vec![b' '; 1_048_577]).unwrap();
    let result = run(&[
        "motion",
        "compile",
        input.to_str().unwrap(),
        "--variables",
        oversized.to_str().unwrap(),
        "--output",
        output.to_str().unwrap(),
    ]);
    assert!(!result.status.success());
    assert!(!output.exists());
    #[cfg(unix)]
    {
        let fifo = root.join("variables.fifo");
        nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRUSR).unwrap();
        let result = run(&[
            "motion",
            "compile",
            input.to_str().unwrap(),
            "--variables",
            fifo.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ]);
        assert!(!result.status.success());
        assert!(!output.exists());
    }
}

#[test]
fn motion_asset_variables_resolve_existing_project_files() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = base
        .join(".tmp")
        .join(format!("motion-asset-vars-{}-{unique}", std::process::id()));
    fs::create_dir_all(root.join("assets")).unwrap();
    // Reuse existing project assets; no image is generated for this check.
    for (source, target) in [
        (
            "examples/collage-cutout/assets/cutout-a.png",
            "assets/a.png",
        ),
        (
            "examples/collage-cutout/assets/cutout-b.png",
            "assets/b.png",
        ),
        (
            "examples/collage-cutout/assets/fonts/NotoSans-Regular.ttf",
            "assets/a.ttf",
        ),
        (
            "examples/collage-cutout/assets/fonts/NotoSans-Regular.ttf",
            "assets/b.ttf",
        ),
    ] {
        fs::copy(base.join(source), root.join(target)).unwrap();
    }
    let input = root.join("motion.json");
    fs::write(
        &input,
        serde_json::to_vec(&json!({
            "format_version":1,"name":"Asset variables","width":320,"height":180,
            "fps":{"numerator":30,"denominator":1},"background":"#101010",
            "theme":{"text":"#ffffff","accent":"#ffb76b","muted":"#888888"},
            "font":{"path":"assets/a.ttf","family":"Noto Sans"},
            "assets":[{"id":"picture","kind":"png","path":"assets/a.png"}],
            "variables":[
              {"id":"face","type":"font","default":{"name":"Noto Sans","source":"assets/a.ttf"}},
              {"id":"picture","type":"image","default":{"url":"assets/a.png","fit":"fill"}}
            ],
            "bindings":[
              {"pointer":"/font/path","variable":"face","field":"source"},
              {"pointer":"/font/family","variable":"face","field":"name"},
              {"pointer":"/assets/0/path","variable":"picture","field":"url"}
            ],
            "scenes":[{"id":"one","duration_frames":30,"elements":[
              {"id":"visual","kind":"image","asset":"picture","x":0,"y":0,"width":120,"height":120},
              {"id":"text","kind":"text","text":"Hello","x":10,"y":130,"size":12}
            ]}]
        }))
        .unwrap(),
    )
    .unwrap();
    for (index, image) in [
        json!({"url":"assets/a.png","fit":"fill"}),
        json!("assets/b.png"),
    ]
    .into_iter()
    .enumerate()
    {
        let vars = root.join(format!("vars-{index}.json"));
        let output = root.join(format!("scene-{index}.json"));
        let font = format!("assets/{}.ttf", if index == 0 { "a" } else { "b" });
        fs::write(
            &vars,
            serde_json::to_vec(
                &json!({"face":{"name":"Noto Sans","source":font}, "picture":image}),
            )
            .unwrap(),
        )
        .unwrap();
        let result = run(&[
            "motion",
            "compile",
            input.to_str().unwrap(),
            "--variables",
            vars.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let valid = run(&["validate", output.to_str().unwrap()]);
        assert!(
            valid.status.success(),
            "{}",
            String::from_utf8_lossy(&valid.stderr)
        );
        let scene: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
        assert_eq!(
            scene["assets"][0]["path"],
            format!("assets/{}.png", if index == 0 { "a" } else { "b" })
        );
        assert_eq!(scene["fonts"][0]["path"], font);
    }
    for (index, image) in [
        json!({"url":"assets/a.png","fit":"cover"}),
        json!("https://example.com/image.png"),
        json!("../escape.png"),
    ]
    .into_iter()
    .enumerate()
    {
        let vars = root.join(format!("invalid-{index}.json"));
        let output = root.join(format!("invalid-scene-{index}.json"));
        fs::write(
            &vars,
            serde_json::to_vec(&json!({"picture":image})).unwrap(),
        )
        .unwrap();
        let result = run(&[
            "motion",
            "compile",
            input.to_str().unwrap(),
            "--variables",
            vars.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ]);
        assert!(!result.status.success());
        assert!(!output.exists());
    }
}
