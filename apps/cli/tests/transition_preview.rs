//! Exercise two independent projects through the real transition-preview command.
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn transition_preview_matches_reference_and_protects_inputs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "transition-preview-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir_all(&root).unwrap();
    let scene = |background| {
        serde_json::json!({
            "schema_version":9, "name":"transition CLI", "width":32, "height":24,
            "fps":{"numerator":30,"denominator":1}, "duration_frames":1,
            "seed":1, "background":background, "fonts":[], "layers":[]
        })
    };
    let from = root.join("from.json");
    let to = root.join("to.json");
    fs::write(
        &from,
        serde_json::to_vec(&scene([0.8, 0.1, 0.2, 1.0])).unwrap(),
    )
    .unwrap();
    fs::write(
        &to,
        serde_json::to_vec(&scene([0.1, 0.2, 0.9, 1.0])).unwrap(),
    )
    .unwrap();
    let output = root.join("preview.png");
    let run = |progress: &str, destination: &Path, backend: &str| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(["transition-preview", "--from-scene"])
            .arg(&from)
            .args(["--from-frame", "0", "--to-scene"])
            .arg(&to)
            .args([
                "--to-frame",
                "0",
                "--progress",
                progress,
                "--backend",
                backend,
                "--output",
            ])
            .arg(destination)
            .output()
            .unwrap()
    };
    let result = run("0.25", &output, "cpu");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let actual =
        rve_graphics::rasterize_png(&fs::read(&output).unwrap(), &Default::default()).unwrap();
    let project_a = rve_project::Project::open(&from).unwrap();
    let project_b = rve_project::Project::open(&to).unwrap();
    // Compute the reference from actual rendered source frames, not the encoded PNG itself.
    let render = |project: &rve_project::Project| {
        rve_render::Renderer::new_with_inputs(
            &project.scene,
            project.render_inputs.clone(),
            rve_render::Backend::Cpu,
        )
        .unwrap()
        .render(&project.scene, 0)
        .unwrap()
    };
    let expected =
        rve_render::flash_through_white_reference(&render(&project_a), &render(&project_b), 0.25)
            .unwrap();
    assert_eq!(actual.rgba, expected.rgba);
    let chromatic = root.join("chromatic.png");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["transition-preview", "--from-scene"])
        .arg(&from)
        .args(["--from-frame", "0", "--to-scene"])
        .arg(&to)
        .args([
            "--to-frame",
            "0",
            "--progress",
            "0.25",
            "--shader",
            "chromatic-split",
            "--backend",
            "cpu",
            "--output",
        ])
        .arg(&chromatic)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let metadata: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(metadata["transition"], "chromatic-split");
    let chromatic =
        rve_graphics::rasterize_png(&fs::read(chromatic).unwrap(), &Default::default()).unwrap();
    let chromatic_expected =
        rve_render::chromatic_split_reference(&render(&project_a), &render(&project_b), 0.25)
            .unwrap();
    assert_eq!(chromatic.rgba, chromatic_expected.rgba);
    assert_ne!(chromatic.rgba, expected.rgba);
    for shader in ["whip-pan", "cinematic-zoom"] {
        let destination = root.join(format!("{shader}.png"));
        let result = Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(["transition-preview", "--from-scene"])
            .arg(&from)
            .args(["--from-frame", "0", "--to-scene"])
            .arg(&to)
            .args([
                "--to-frame",
                "0",
                "--progress",
                "0.25",
                "--shader",
                shader,
                "--backend",
                "cpu",
                "--output",
            ])
            .arg(&destination)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let metadata: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(metadata["transition"], shader);
        let actual =
            rve_graphics::rasterize_png(&fs::read(destination).unwrap(), &Default::default())
                .unwrap();
        let a = render(&project_a);
        let b = render(&project_b);
        let expected = if shader == "whip-pan" {
            rve_render::whip_pan_reference(&a, &b, 0.25).unwrap()
        } else {
            rve_render::cinematic_zoom_reference(&a, &b, 0.25).unwrap()
        };
        assert_eq!(actual.rgba, expected.rgba);
    }
    let before = fs::read(&to).unwrap();
    assert!(!run("0.25", &to, "cpu").status.success());
    assert_eq!(fs::read(&to).unwrap(), before);
    let invalid = root.join("invalid.png");
    assert!(!run("NaN", &invalid, "cpu").status.success());
    assert!(!invalid.exists());

    #[cfg(feature = "gpu")]
    if std::env::var_os("RVE_VERIFY_TRANSITION_GPU").is_some() {
        let gpu_output = root.join("gpu.png");
        let result = run("0.25", &gpu_output, "gpu");
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let gpu = rve_graphics::rasterize_png(&fs::read(gpu_output).unwrap(), &Default::default())
            .unwrap();
        // Source rasterization itself may differ slightly between the CPU and GPU backends.
        assert!(
            gpu.rgba
                .iter()
                .zip(&expected.rgba)
                .all(|(a, b)| a.abs_diff(*b) <= 2)
        );
    }
}
