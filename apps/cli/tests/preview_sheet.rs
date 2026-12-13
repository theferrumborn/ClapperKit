//! Exercise ordered, bounded contact sheets through the real CLI.
use rve_project::Project;
use rve_render::{Backend, Frame, Renderer};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn invoke(scene: &Path, output: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("preview-sheet")
        .arg(scene)
        .args(args)
        .arg("--output")
        .arg(output)
        .output()
        .unwrap()
}

#[test]
fn sheet_matches_individually_rendered_frames_and_rejects_unsafe_requests() {
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp");
    fs::create_dir_all(&parent).unwrap();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = parent.join(format!("preview-sheet-{}-{nonce}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let scene = root.join("scene.json");
    let asset = root.join("asset.svg");
    let asset_bytes = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1\" height=\"1\"></svg>";
    fs::write(&asset, asset_bytes).unwrap();
    let bytes = serde_json::to_vec(&json!({"schema_version":2,"name":"ordered sheet",
        "width":16,"height":16,"fps":{"numerator":30,"denominator":1},"duration_frames":3,
        "background":[0,0,0,1],"fonts":[],"assets":[{"id":"unused","path":"asset.svg","kind":"svg"}],"layers":[{"id":"dot",
        "content":{"type":"circle","radius":2},"color":[1,0,0,1],
        "transform":{"x":3,"y":8},"animations":[{"property":"x","keyframes":[
        {"frame":0,"value":3},{"frame":2,"value":13}]}]}]}))
    .unwrap();
    fs::write(&scene, &bytes).unwrap();
    let output = root.join("sheet.png");
    let arguments = [
        "--frame",
        "2",
        "--frame",
        "0",
        "--frame",
        "2",
        "--frame",
        "1",
        "--columns",
        "2",
    ];
    let result = invoke(&scene, &output, &arguments);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["frames"], json!([2, 0, 2, 1]));
    assert_eq!(
        (report["width"].as_u64(), report["height"].as_u64()),
        (Some(32), Some(32))
    );
    // Assemble the independent expected layout from the public renderer output.
    let project = Project::open(&scene).unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let mut expected = Frame {
        width: 32,
        height: 32,
        rgba: vec![0; 32 * 32 * 4],
    };
    for (cell, frame) in [2, 0, 2, 1].into_iter().enumerate() {
        let image = renderer.render(&project.scene, frame).unwrap();
        for row in 0..16 {
            let dst = ((cell / 2 * 16 + row) * 32 + cell % 2 * 16) * 4;
            expected.rgba[dst..dst + 64].copy_from_slice(&image.rgba[row * 64..row * 64 + 64]);
        }
    }
    let expected_path = root.join("expected.png");
    expected.save_png(&expected_path).unwrap();
    assert_eq!(
        fs::read(&output).unwrap(),
        fs::read(&expected_path).unwrap()
    );
    let again = root.join("again.png");
    assert!(invoke(&scene, &again, &arguments).status.success());
    assert_eq!(fs::read(&output).unwrap(), fs::read(again).unwrap());
    // An incomplete last row must leave its unoccupied cell transparent.
    let partial = root.join("partial.png");
    assert!(
        invoke(
            &scene,
            &partial,
            &[
                "--frame",
                "2",
                "--frame",
                "0",
                "--frame",
                "1",
                "--columns",
                "2"
            ]
        )
        .status
        .success()
    );
    let mut partial_reference = expected.clone();
    let third = renderer.render(&project.scene, 1).unwrap();
    for row in 0..16 {
        let left = ((16 + row) * 32) * 4;
        partial_reference.rgba[left..left + 64]
            .copy_from_slice(&third.rgba[row * 64..row * 64 + 64]);
        partial_reference.rgba[left + 64..left + 128].fill(0);
    }
    let partial_expected = root.join("partial-expected.png");
    partial_reference.save_png(&partial_expected).unwrap();
    assert_eq!(
        fs::read(partial).unwrap(),
        fs::read(partial_expected).unwrap()
    );
    if std::env::var_os("RVE_SHEET_GPU_TEST").is_some() {
        let mut gpu_args = arguments.to_vec();
        gpu_args.extend(["--backend", "gpu"]);
        let gpu_output = root.join("gpu-sheet.png");
        let result = invoke(&scene, &gpu_output, &gpu_args);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        eprintln!("sheet GPU adapter: {}", report["gpu_adapter"]);
        assert!(
            report["gpu_adapter"]
                .as_str()
                .is_some_and(|value| !value.is_empty())
        );
        let mut gpu =
            Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Gpu)
                .unwrap();
        for (cell, frame) in [2, 0, 2, 1].into_iter().enumerate() {
            let image = gpu.render(&project.scene, frame).unwrap();
            for row in 0..16 {
                let dst = ((cell / 2 * 16 + row) * 32 + cell % 2 * 16) * 4;
                expected.rgba[dst..dst + 64].copy_from_slice(&image.rgba[row * 64..row * 64 + 64]);
            }
        }
        let gpu_expected = root.join("gpu-expected.png");
        expected.save_png(&gpu_expected).unwrap();
        assert_eq!(
            fs::read(gpu_output).unwrap(),
            fs::read(gpu_expected).unwrap()
        );
    }
    // A single-frame request works with the default single column.
    assert!(
        invoke(&scene, &root.join("single.png"), &["--frame", "0"])
            .status
            .success()
    );
    for (n, args) in [
        vec!["--frame", "3", "--columns", "1"],
        vec!["--frame", "0", "--columns", "0"],
        vec!["--frame", "0", "--columns", "2"],
    ]
    .into_iter()
    .enumerate()
    {
        let path = root.join(format!("invalid-{n}.png"));
        fs::write(&path, b"untouched").unwrap();
        assert!(!invoke(&scene, &path, &args).status.success());
        assert_eq!(fs::read(path).unwrap(), b"untouched");
    }
    // Input files and hardlink aliases cannot be replaced by an output sheet.
    assert!(
        !invoke(&scene, &scene, &["--frame", "0", "--columns", "1"])
            .status
            .success()
    );
    assert!(
        !invoke(&scene, &asset, &["--frame", "0", "--columns", "1"])
            .status
            .success()
    );
    assert_eq!(fs::read(&asset).unwrap(), asset_bytes);
    let too_many: Vec<&str> = std::iter::repeat_n(["--frame", "0"], 17)
        .flatten()
        .collect();
    assert!(
        !invoke(&scene, &root.join("many.png"), &too_many)
            .status
            .success()
    );
    assert!(!root.join("many.png").exists());
    #[cfg(unix)]
    {
        let alias = root.join("scene-alias");
        fs::hard_link(&scene, &alias).unwrap();
        assert!(
            !invoke(&scene, &alias, &["--frame", "0", "--columns", "1"])
                .status
                .success()
        );
        let asset_alias = root.join("asset-alias");
        fs::hard_link(&asset, &asset_alias).unwrap();
        assert!(
            !invoke(&scene, &asset_alias, &["--frame", "0", "--columns", "1"])
                .status
                .success()
        );
    }
    assert_eq!(fs::read(&scene).unwrap(), bytes);
    fs::remove_dir_all(root).unwrap();
}
