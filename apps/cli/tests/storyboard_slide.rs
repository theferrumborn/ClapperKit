//! Real CLI and full-frame CPU checks for four linked slide-over directions.
use rve_project::Project;
use rve_render::{Backend, Frame, Renderer};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn run(args: &[&str]) {
    let output = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn write(root: &Path, name: &str, value: &Value) -> String {
    let path = root.join(name);
    fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
    path.to_str().unwrap().to_owned()
}

#[test]
fn linked_slides_cover_canvas_and_keep_outgoing_content_stationary() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = base
        .join(".tmp")
        .join(format!("story-slide-{}", std::process::id()));
    fs::create_dir_all(root.join("assets")).unwrap();
    fs::copy(
        base.join("examples/collage-recipes/assets/fonts/NotoSans-Regular.ttf"),
        root.join("assets/font.ttf"),
    )
    .unwrap();
    for (name, color) in [("red", [255, 0, 0, 255]), ("blue", [0, 0, 255, 255])] {
        Frame {
            width: 8,
            height: 8,
            rgba: color.repeat(64),
        }
        .save_png(root.join(format!("assets/{name}.png")))
        .unwrap();
    }
    // Four spatial markers distinguish stationary outgoing content from a push.
    let mut patterned = Frame {
        width: 32,
        height: 32,
        rgba: [255, 0, 0, 255].repeat(1024),
    };
    for y in 0..32 {
        for x in 0..32 {
            if ((4..8).contains(&x) || (24..28).contains(&x))
                && ((4..8).contains(&y) || (24..28).contains(&y))
            {
                patterned.rgba[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4].copy_from_slice(&[255; 4]);
            }
        }
    }
    patterned
        .save_png(root.join("assets/patterned.png"))
        .unwrap();
    let shot = |role: &str, asset: &str, start: &str, enter: &str, exit: &str, end: &str| {
        json!({
        "shot":{"role":role,"asset":asset,"caption_slot":role,"matte_token":"matte",
            "start_event":start,"enter_end_event":enter,"exit_start_event":exit,"end_event":end},
        "source_size":[8,8],"poses":[{"frame":0,"zoom":1,"alignment":[0.5,0.5]},
            {"frame":5,"zoom":1,"alignment":[0.5,0.5]}]})
    };
    let eased = json!({"version":3,"motion":{"version":2,"caption":[0.1,0.9,0.8],"font_size":0.04,
        "shots":[shot("one","red","start","enter","push","joined"),
                 shot("two","blue","push","joined","exit","end")]},"easing":["linear","linear"]});
    let request = json!({"authoring_version":1,"recipe":{"id":"storyboard-shots","revision":5},
        "instance_id":"story","name":"Slide check","canvas":{"width":32,"height":32,"fps":{"numerator":30,"denominator":1}},
        "timeline":{"duration_frames":55,"events":{"start":0,"enter":5,"push":20,"joined":30,"exit":45,"end":50}},
        "content":{"text":{"one":"A","two":"B"}},"theme":{"background":[0,1,0,1],"matte":[0,0,0,1],
        "image":[1,1,1,1],"ink":[1,1,1,0]},"parameters":{},"seed":1,
        "fonts":[{"id":"sans","path":"assets/font.ttf","family":"Noto Sans"}],
        "assets":[{"id":"red","path":"assets/red.png","kind":"png"},{"id":"blue","path":"assets/blue.png","kind":"png"}]});
    let request_path = write(&root, "request.json", &request);
    for direction in ["left", "right", "up", "down"] {
        let layout = write(
            &root,
            &format!("{direction}.layout.json"),
            &json!({"version":5,"eased":eased,"direction":direction}),
        );
        let definition = root.join(format!("{direction}.definition.json"));
        let scene = root.join(format!("{direction}.scene.json"));
        let preview = root.join(format!("{direction}.png"));
        run(&[
            "styles",
            "storyboard",
            &layout,
            "--output",
            definition.to_str().unwrap(),
        ]);
        run(&[
            "styles",
            "compile",
            definition.to_str().unwrap(),
            &request_path,
            "--output",
            scene.to_str().unwrap(),
        ]);
        run(&[
            "preview",
            scene.to_str().unwrap(),
            "--backend",
            "cpu",
            "--frame",
            "25",
            "--no-cache",
            "--output",
            preview.to_str().unwrap(),
        ]);
        let project = Project::open(&scene).unwrap();
        let mut renderer =
            Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
                .unwrap();
        for tick in [20, 25, 30] {
            let frame = renderer.render(&project.scene, tick).unwrap();
            for (index, pixel) in frame.rgba.chunks_exact(4).enumerate() {
                let (x, y) = (index % 32, index / 32);
                // Green background and black mattes make any uncovered seam fail this oracle.
                let incoming = tick == 30
                    || tick == 25
                        && match direction {
                            "left" => x >= 16,
                            "right" => x < 16,
                            "up" => y >= 16,
                            "down" => y < 16,
                            _ => unreachable!(),
                        };
                assert_eq!(
                    pixel,
                    if incoming {
                        &[0, 0, 255, 255]
                    } else {
                        &[255, 0, 0, 255]
                    },
                    "{direction} frame {tick} ({x},{y})"
                );
            }
        }
        for tick in 20..=30 {
            let frame = renderer.render(&project.scene, tick).unwrap();
            // Subpixel edges must not expose the deliberately green root backdrop.
            assert!(
                frame.rgba.chunks_exact(4).all(|p| p[1] == 0 && p[3] == 255),
                "uncovered {direction} frame {tick}"
            );
        }
        let mut patterned_inputs = project.render_inputs.clone();
        patterned_inputs.asset_bytes.insert(
            "red".into(),
            fs::read(root.join("assets/patterned.png")).unwrap().into(),
        );
        let mut patterned_renderer =
            Renderer::new_with_inputs(&project.scene, patterned_inputs, Backend::Cpu).unwrap();
        let frame = patterned_renderer.render(&project.scene, 25).unwrap();
        let (x, y) = match direction {
            "left" | "up" => (5, 5),
            "right" => (26, 5),
            "down" => (5, 26),
            _ => unreachable!(),
        };
        // This uncovered outgoing marker stays at its original position during slide-over.
        assert_eq!(
            &frame.rgba[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4],
            &[255; 4],
            "moving outgoing {direction}"
        );

        // Version 6 preserves linear v5 output and changes only the chosen easing.
        let mut next_request = request.clone();
        next_request["recipe"]["revision"] = json!(6);
        let next_request_path = write(
            &root,
            &format!("{direction}.v6.request.json"),
            &next_request,
        );
        for curve in ["linear", "ease_in_out"] {
            let layout = write(
                &root,
                &format!("{direction}.{curve}.v6.layout.json"),
                &json!({"version":6,"slide":{"version":5,"eased":eased,"direction":direction},
                    "transition_easing":curve}),
            );
            let definition = root.join(format!("{direction}.{curve}.v6.definition.json"));
            let scene = root.join(format!("{direction}.{curve}.v6.scene.json"));
            run(&[
                "styles",
                "storyboard",
                &layout,
                "--output",
                definition.to_str().unwrap(),
            ]);
            run(&[
                "styles",
                "compile",
                definition.to_str().unwrap(),
                &next_request_path,
                "--output",
                scene.to_str().unwrap(),
            ]);
            let next = Project::open(&scene).unwrap();
            let mut next_renderer =
                Renderer::new_with_inputs(&next.scene, next.render_inputs.clone(), Backend::Cpu)
                    .unwrap();
            #[cfg(feature = "gpu")]
            let mut gpu = if curve == "ease_in_out" {
                let renderer = Renderer::new_with_inputs(
                    &next.scene,
                    next.render_inputs.clone(),
                    Backend::Gpu,
                )
                .unwrap();
                // Record the real adapter rather than inferring it from the host CPU.
                println!(
                    "{direction} GPU adapter: {}",
                    renderer.gpu_adapter_info().unwrap()
                );
                Some(renderer)
            } else {
                None
            };
            for tick in 20..=30 {
                let actual = next_renderer.render(&next.scene, tick).unwrap();
                let old = renderer.render(&project.scene, tick).unwrap();
                #[cfg(feature = "gpu")]
                if let Some(renderer) = gpu.as_mut() {
                    let gpu_frame = renderer.render(&next.scene, tick).unwrap();
                    let maximum = actual
                        .rgba
                        .iter()
                        .zip(&gpu_frame.rgba)
                        .map(|(cpu, gpu)| cpu.abs_diff(*gpu))
                        .max()
                        .unwrap();
                    // Retain the existing raw RGBA threshold, including transparent pixels.
                    assert!(
                        maximum <= 8,
                        "{direction} frame {tick} GPU RGBA error {maximum}"
                    );
                    println!("{direction} frame {tick}: maximum RGBA error {maximum}");
                }
                // Incoming antialiasing may mix shots, but must never expose the green backdrop.
                assert!(
                    actual
                        .rgba
                        .chunks_exact(4)
                        .all(|p| p[1] == 0 && p[3] == 255),
                    "uncovered eased {direction} frame {tick}"
                );
                if curve == "linear" || tick == 20 || tick == 25 || tick == 30 {
                    assert_eq!(actual.rgba, old.rgba, "{direction} {curve} frame {tick}");
                } else if tick == 22 {
                    assert_ne!(actual.rgba, old.rgba, "easing did not change {direction}");
                }
            }
            if direction == "left" && curve == "ease_in_out" {
                // Captured source dimensions override misleading authored aspect hints.
                let mut wrong_aspect = json!({"version":6,"slide":{"version":5,
                    "eased":eased,"direction":direction},"transition_easing":curve});
                wrong_aspect["slide"]["eased"]["motion"]["shots"][0]["source_size"] =
                    json!([16, 8]);
                let captured_layout = write(&root, "captured.v6.layout.json", &wrong_aspect);
                let captured_definition = root.join("captured.v6.definition.json");
                let captured_scene = root.join("captured.v6.scene.json");
                run(&[
                    "styles",
                    "storyboard",
                    &captured_layout,
                    "--assets-from",
                    scene.to_str().unwrap(),
                    "--output",
                    captured_definition.to_str().unwrap(),
                ]);
                run(&[
                    "styles",
                    "compile",
                    captured_definition.to_str().unwrap(),
                    &next_request_path,
                    "--output",
                    captured_scene.to_str().unwrap(),
                ]);
                let captured = Project::open(&captured_scene).unwrap();
                let mut captured_renderer = Renderer::new_with_inputs(
                    &captured.scene,
                    captured.render_inputs.clone(),
                    Backend::Cpu,
                )
                .unwrap();
                assert_eq!(
                    captured_renderer.render(&captured.scene, 22).unwrap().rgba,
                    next_renderer.render(&next.scene, 22).unwrap().rgba
                );

                // Unsupported curves fail before publishing a definition.
                wrong_aspect["transition_easing"] = json!("overshoot");
                let invalid_layout = write(&root, "invalid.v6.layout.json", &wrong_aspect);
                let invalid_output = root.join("invalid.v6.definition.json");
                let invalid = Command::new(env!("CARGO_BIN_EXE_rve"))
                    .args([
                        "styles",
                        "storyboard",
                        &invalid_layout,
                        "--output",
                        invalid_output.to_str().unwrap(),
                    ])
                    .output()
                    .unwrap();
                assert!(!invalid.status.success());
                assert!(!invalid_output.exists());
            }
        }
    }
    if std::env::var_os("RVE_STORY_SLIDE_KEEP").is_some() {
        println!("storyboard slide fixture: {}", root.display());
    } else {
        fs::remove_dir_all(root).unwrap();
    }
}
