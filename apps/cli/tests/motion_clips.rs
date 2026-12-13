//! Exercise CLI-authored clip timing against an independently authored Scene24.
#![cfg(feature = "clip-decode")]
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn motion_clip_matches_direct_scene_at_trimmed_local_frames() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = base
        .join(".tmp")
        .join(format!("motion-clip-{}-{nonce}", std::process::id()));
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
    let mut input = json!({"format_version":1,"name":"motion clip","width":320,"height":180,
        "fps":{"numerator":30,"denominator":1},"background":"#000000",
        "theme":{"text":"#ffffff","accent":"#ffffff","muted":"#ffffff"},
        "font":{"path":"font.ttf","family":"Noto Sans"},
        "assets":[{"id":"clip","kind":"clip","path":"clip.mp4"}],
        "scenes":[{"id":"one","duration_frames":30,"elements":[{"id":"video","kind":"video_clip",
            "asset":"clip","x":0,"y":0,"width":320,"height":180,"start_frame":5,"end_frame":25,
            "animate":[{"property":"x","from":0,"to":10,"start_frame":5,"end_frame":15,"easing":"linear"}],
            "clip":{"source_fps":{"numerator":30000,"denominator":1001},"source_start_frame":10,"source_frames":25}}]}]});
    let source = root.join("motion.json");
    let output = root.join("motion-scene.json");
    fs::write(&source, serde_json::to_vec(&input).unwrap()).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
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
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let compiled: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
    assert_eq!(compiled["schema_version"], rve_scene::SCHEMA_VERSION);
    let mut direct = json!({"schema_version":24,"name":"direct","width":320,"height":180,
        "fps":{"numerator":30,"denominator":1},"duration_frames":30,"background":[0,0,0,1],"fonts":[],
        "assets":[{"id":"clip","kind":"clip","path":"clip.mp4"}],
        "layers":[{"id":"video","start_frame":5,"end_frame":25,"color":[1,1,1,1],
          "animations":[{"property":"x","keyframes":[{"frame":0,"value":0,"easing":{"type":"linear"}},{"frame":10,"value":10,"easing":{"type":"linear"}}]}],
          "timeline":{"stages":[{"mapping":{"start_frame":5,"delay_frames":0,"stagger_frames":0,
            "duration_frames":20,"iterations":1,"direction":"normal"},"stagger_index":0}]},
          "content":{"type":"video_clip","asset":"clip","width":320,"height":180,
          "source_fps":{"numerator":30000,"denominator":1001},"source_start_frame":10,"source_frames":25}}]});
    let direct_path = root.join("direct.json");
    fs::write(&direct_path, serde_json::to_vec(&direct).unwrap()).unwrap();
    let actual = rve_project::Project::open(&output).unwrap();
    let expected = rve_project::Project::open(&direct_path).unwrap();
    let mut a = rve_render::Renderer::new_with_inputs(
        &actual.scene,
        actual.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap();
    let mut b = rve_render::Renderer::new_with_inputs(
        &expected.scene,
        expected.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap();
    // A visibility start of 5 begins at source index 10, not source index 14.
    let provider = actual.render_inputs.clip_provider("clip").unwrap();
    let expected_identity = provider
        .frame_at(10010, std::num::NonZeroU32::new(30000).unwrap())
        .unwrap()
        .unwrap()
        .identity();
    let prepared = a.prepare_frame(&actual.scene, 5).unwrap();
    assert_eq!(prepared.clip_identities()[0].1, expected_identity);
    // Compare complete frames before, during, and after the nonzero visibility window.
    for frame in [0, 5, 6, 15, 24, 25] {
        assert_eq!(
            a.render(&actual.scene, frame).unwrap().rgba,
            b.render(&expected.scene, frame).unwrap().rgba,
            "frame {frame}"
        );
    }
    #[cfg(feature = "gpu")]
    if std::env::var_os("RVE_VERIFY_MOTION_CLIP_GPU").is_some() {
        let mut gpu = rve_render::Renderer::new_with_inputs(
            &actual.scene,
            actual.render_inputs.clone(),
            rve_render::Backend::Gpu,
        )
        .unwrap();
        eprintln!(
            "GPU adapter: {}",
            gpu.gpu_adapter_info().unwrap_or("unreported")
        );
        for frame in [0, 5, 6, 15, 24, 25] {
            let cpu = a.render(&actual.scene, frame).unwrap();
            let gpu_frame = gpu.render(&actual.scene, frame).unwrap();
            let max = cpu
                .rgba
                .iter()
                .zip(&gpu_frame.rgba)
                .map(|(x, y)| x.abs_diff(*y))
                .max()
                .unwrap();
            eprintln!("integer clip frame {frame}: CPU/GPU max {max}");
            assert!(max <= 3, "frame {frame}: CPU/GPU max {max}");
        }
    }
    // Compare independently authored content at fractional placement and dimensions.
    let element = &mut input["scenes"][0]["elements"][0];
    element["y"] = json!(0.5);
    element["width"] = json!(319.5);
    element["height"] = json!(179.25);
    element["animate"][0]["from"] = json!(0.25);
    element["animate"][0]["to"] = json!(10.25);
    direct["layers"][0]["transform"] = json!({"y":0.5});
    direct["layers"][0]["content"]["width"] = json!(319.5);
    direct["layers"][0]["content"]["height"] = json!(179.25);
    direct["layers"][0]["animations"][0]["keyframes"][0]["value"] = json!(0.25);
    direct["layers"][0]["animations"][0]["keyframes"][1]["value"] = json!(10.25);
    fs::write(&source, serde_json::to_vec(&input).unwrap()).unwrap();
    fs::write(&direct_path, serde_json::to_vec(&direct).unwrap()).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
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
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let actual = rve_project::Project::open(&output).unwrap();
    let expected = rve_project::Project::open(&direct_path).unwrap();
    let mut a = rve_render::Renderer::new_with_inputs(
        &actual.scene,
        actual.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap();
    let mut b = rve_render::Renderer::new_with_inputs(
        &expected.scene,
        expected.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap();
    #[cfg(feature = "gpu")]
    let mut fractional_gpu = if std::env::var_os("RVE_VERIFY_MOTION_CLIP_GPU").is_some() {
        Some(
            rve_render::Renderer::new_with_inputs(
                &actual.scene,
                actual.render_inputs.clone(),
                rve_render::Backend::Gpu,
            )
            .unwrap(),
        )
    } else {
        None
    };
    for frame in [5, 6, 15, 24] {
        let actual_frame = a.render(&actual.scene, frame).unwrap();
        let expected_frame = b.render(&expected.scene, frame).unwrap();
        let differences = actual_frame
            .rgba
            .iter()
            .zip(&expected_frame.rgba)
            .map(|(x, y)| x.abs_diff(*y))
            .collect::<Vec<_>>();
        let max = *differences.iter().max().unwrap();
        let mean = differences.iter().map(|x| u64::from(*x)).sum::<u64>() as f64
            / differences.len() as f64;
        eprintln!("fractional clip frame {frame}: CPU/reference max {max}, mean {mean:.6}");
        assert!(
            max <= 3,
            "frame {frame}: CPU/reference max {max}, mean {mean:.6}"
        );
        #[cfg(feature = "gpu")]
        if let Some(gpu) = &mut fractional_gpu {
            let gpu_frame = gpu.render(&actual.scene, frame).unwrap();
            let max = actual_frame
                .rgba
                .iter()
                .zip(&gpu_frame.rgba)
                .map(|(x, y)| x.abs_diff(*y))
                .max()
                .unwrap();
            eprintln!("fractional clip frame {frame}: CPU/GPU max {max}");
            assert!(max <= 3, "fractional frame {frame}: CPU/GPU max {max}");
        }
    }

    for (name, points, reference_keys) in [
        (
            "boundary",
            json!([{"frame":0,"value":0,"easing":"ease_in_out"},{"frame":5,"value":0.25,"easing":"linear"},{"frame":15,"value":10.25}]),
            json!([{"frame":0,"value":0.25,"easing":{"type":"linear"}},{"frame":10,"value":10.25,"easing":{"type":"linear"}}]),
        ),
        (
            "held",
            json!([{"frame":0,"value":0,"easing":"ease_in_out"},{"frame":3,"value":0.25}]),
            json!([{"frame":0,"value":0.25,"easing":{"type":"linear"}}]),
        ),
        (
            "crossing",
            json!([{"frame":0,"value":0.25,"easing":"linear"},{"frame":10,"value":10.25}]),
            json!([{"frame":0,"value":5.25,"easing":{"type":"linear"}},{"frame":5,"value":10.25,"easing":{"type":"linear"}}]),
        ),
    ] {
        // The reference is authored independently in the clip-local clock.
        let element = &mut input["scenes"][0]["elements"][0];
        element.as_object_mut().unwrap().remove("animate");
        element["keyframes"] = json!([{"property":"x","points":points}]);
        direct["layers"][0]["animations"][0]["keyframes"] = reference_keys;
        fs::write(&source, serde_json::to_vec(&input).unwrap()).unwrap();
        fs::write(&direct_path, serde_json::to_vec(&direct).unwrap()).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_rve"))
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
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let wire: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
        assert_eq!(
            wire["layers"][0]["content"]["type"], "video_clip",
            "{name} must avoid an intermediate surface"
        );
        if name == "crossing" {
            assert_eq!(wire["schema_version"], rve_scene::SCHEMA_VERSION);
            assert_eq!(
                wire["layers"][0]["clip_clock"],
                json!({"numerator":1,"denominator":1})
            );
        }
        let actual = rve_project::Project::open(&output).unwrap();
        let reference = rve_project::Project::open(&direct_path).unwrap();
        let mut a = rve_render::Renderer::new_with_inputs(
            &actual.scene,
            actual.render_inputs.clone(),
            rve_render::Backend::Cpu,
        )
        .unwrap();
        let mut b = rve_render::Renderer::new_with_inputs(
            &reference.scene,
            reference.render_inputs.clone(),
            rve_render::Backend::Cpu,
        )
        .unwrap();
        #[cfg(feature = "gpu")]
        let mut gpu = if std::env::var_os("RVE_VERIFY_MOTION_CLIP_GPU").is_some() {
            Some(
                rve_render::Renderer::new_with_inputs(
                    &actual.scene,
                    actual.render_inputs.clone(),
                    rve_render::Backend::Gpu,
                )
                .unwrap(),
            )
        } else {
            None
        };
        for frame in [5, 6, 15, 24] {
            let cpu = a.render(&actual.scene, frame).unwrap();
            assert_eq!(
                cpu.rgba,
                b.render(&reference.scene, frame).unwrap().rgba,
                "{name} frame {frame}"
            );
            #[cfg(feature = "gpu")]
            if let Some(gpu) = &mut gpu {
                let frame_gpu = gpu.render(&actual.scene, frame).unwrap();
                let max = cpu
                    .rgba
                    .iter()
                    .zip(&frame_gpu.rgba)
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap();
                eprintln!("{name} frame {frame}: CPU/GPU max {max}");
                assert!(max <= 3, "{name} frame {frame}: CPU/GPU max {max}");
            }
        }
    }
    // Check a crossing cubic against independently evaluated owner-clock positions.
    input["scenes"][0]["elements"][0]["keyframes"][0]["points"][0]["easing"] = json!("ease_in_out");
    fs::write(&source, serde_json::to_vec(&input).unwrap()).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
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
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let cubic = rve_project::Project::open(&output).unwrap();
    let mut renderer = rve_render::Renderer::new_with_inputs(
        &cubic.scene,
        cubic.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap();
    let independent_track:rve_scene::Track=serde_json::from_value(json!({"property":"x","keyframes":[
      {"frame":0,"value":0.25,"easing":{"type":"cubic_bezier","x1":0.42,"y1":0.0,"x2":0.58,"y2":1.0}},
      {"frame":10,"value":10.25,"easing":{"type":"linear"}}]})).unwrap();
    direct["layers"][0]["animations"] = json!([]);
    for frame in [5, 6, 8, 9] {
        direct["layers"][0]["transform"]["x"] = json!(independent_track.evaluate(frame));
        fs::write(&direct_path, serde_json::to_vec(&direct).unwrap()).unwrap();
        let reference = rve_project::Project::open(&direct_path).unwrap();
        let mut ref_renderer = rve_render::Renderer::new_with_inputs(
            &reference.scene,
            reference.render_inputs.clone(),
            rve_render::Backend::Cpu,
        )
        .unwrap();
        assert_eq!(
            renderer.render(&cubic.scene, frame).unwrap().rgba,
            ref_renderer.render(&reference.scene, frame).unwrap().rgba,
            "cubic crossing frame {frame}"
        );
    }
    // A non-unit rate changes only the clip source clock, not the parent transform.
    input["scenes"][0]["elements"][0]["clip"]["playback_rate"] =
        json!({"numerator":1,"denominator":2});
    fs::write(&source, serde_json::to_vec(&input).unwrap()).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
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
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let wire: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
    assert_eq!(wire["schema_version"], rve_scene::SCHEMA_VERSION);
    assert_eq!(
        wire["layers"][0]["clip_clock"],
        json!({"numerator":1,"denominator":2})
    );
    let project = rve_project::Project::open(&output).unwrap();
    let provider = project.render_inputs.clip_provider("clip").unwrap();
    let mut renderer = rve_render::Renderer::new_with_inputs(
        &project.scene,
        project.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap();
    let scale = std::num::NonZeroU32::new(30000).unwrap();
    for (frame, index) in [(5, 10), (6, 10), (7, 10), (8, 11), (15, 14)] {
        let expected = provider
            .frame_at(index * 1001, scale)
            .unwrap()
            .unwrap()
            .identity();
        let prepared = renderer.prepare_frame(&project.scene, frame).unwrap();
        assert_eq!(
            prepared.clip_identities()[0].1,
            expected,
            "half speed at frame {frame}"
        );
    }
    assert_eq!(
        project.scene.layers[0].evaluated_transform(5).x,
        independent_track.evaluate(5)
    );
    #[cfg(feature = "gpu")]
    if std::env::var_os("RVE_VERIFY_MOTION_CLIP_GPU").is_some() {
        let mut gpu = rve_render::Renderer::new_with_inputs(
            &project.scene,
            project.render_inputs.clone(),
            rve_render::Backend::Gpu,
        )
        .unwrap();
        for frame in [5, 8, 15] {
            let cpu = renderer.render(&project.scene, frame).unwrap();
            let actual = gpu.render(&project.scene, frame).unwrap();
            let max = cpu
                .rgba
                .iter()
                .zip(&actual.rgba)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            eprintln!("half-speed frame {frame}: CPU/GPU max {max}");
            assert!(max <= 3, "half-speed frame {frame}: CPU/GPU max {max}");
        }
    }
    input["scenes"][0]["elements"][0]["clip"]["playback_rate"] =
        json!({"numerator":1,"denominator":0});
    fs::write(&source, serde_json::to_vec(&input).unwrap()).unwrap();
    let bad = root.join("bad-rate.json");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "motion",
            "compile",
            source.to_str().unwrap(),
            "--output",
            bad.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(!bad.exists());
}
