//! Public preparation, compilation and preview for data-driven caption windows.
use std::{fs, path::Path, process::Command};

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap()
}
fn success(args: &[&str]) {
    let output = run(args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn captions_prepare_compile_preview_and_preserve_destinations() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = base
        .join(".tmp")
        .join(format!("caption-windows-cli-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::create_dir_all(root.join("assets/fonts")).unwrap();
    fs::copy(
        base.join("examples/caption-sequence/assets/fonts/NotoSans-Regular.ttf"),
        root.join("assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let layout = root.join("layout.json");
    let definition = root.join("recipe.json");
    let request = root.join("request.json");
    let scene = root.join("scene.json");
    let image = root.join("preview.png");
    fs::write(
        &layout,
        include_bytes!("../../../examples/caption-sequence/windows.layout.json"),
    )
    .unwrap();
    fs::write(
        &request,
        include_bytes!("../../../examples/caption-sequence/windows.request.json"),
    )
    .unwrap();
    let args = [
        "styles",
        "captions",
        layout.to_str().unwrap(),
        "--output",
        definition.to_str().unwrap(),
    ];
    success(&args);
    let bytes = fs::read(&definition).unwrap();
    assert!(!run(&args).status.success());
    assert_eq!(bytes, fs::read(&definition).unwrap());
    let source = fs::read(&layout).unwrap();
    assert!(
        !run(&[
            "styles",
            "captions",
            layout.to_str().unwrap(),
            "--output",
            layout.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert_eq!(source, fs::read(&layout).unwrap());
    let reserved = root.join(".rve/recipe.json");
    assert!(
        !run(&[
            "styles",
            "captions",
            layout.to_str().unwrap(),
            "--output",
            reserved.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert!(!root.join(".rve").exists());
    success(&[
        "styles",
        "compile",
        definition.to_str().unwrap(),
        request.to_str().unwrap(),
        "--output",
        scene.to_str().unwrap(),
    ]);
    let fitted = root.join("fitted.json");
    let fit_args = [
        "styles",
        "fit-captions",
        scene.to_str().unwrap(),
        layout.to_str().unwrap(),
        request.to_str().unwrap(),
        "--min-size",
        "6",
        "--max-size",
        "40",
        "--steps",
        "17",
        "--output",
        fitted.to_str().unwrap(),
    ];
    let fit_output = run(&fit_args);
    assert!(
        fit_output.status.success(),
        "{}",
        String::from_utf8_lossy(&fit_output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&fit_output.stdout).unwrap();
    assert_eq!(report["fits"].as_array().unwrap().len(), 4);
    let fitted_bytes = fs::read(&fitted).unwrap();
    assert!(!run(&fit_args).status.success());
    assert_eq!(fs::read(&fitted).unwrap(), fitted_bytes);
    // A stale request must fail before any destination is published.
    let mut stale: serde_json::Value =
        serde_json::from_slice(&fs::read(&request).unwrap()).unwrap();
    stale["content"]["text"]["a"] = "changed".into();
    let stale_path = root.join("stale.json");
    let invalid_fit = root.join("invalid-fit.json");
    fs::write(&stale_path, serde_json::to_vec(&stale).unwrap()).unwrap();
    assert!(
        !run(&[
            "styles",
            "fit-captions",
            scene.to_str().unwrap(),
            layout.to_str().unwrap(),
            stale_path.to_str().unwrap(),
            "--min-size",
            "6",
            "--max-size",
            "40",
            "--output",
            invalid_fit.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert!(!invalid_fit.exists());
    success(&[
        "preview",
        scene.to_str().unwrap(),
        "--frame",
        "36",
        "--backend",
        "cpu",
        "--no-cache",
        "--output",
        image.to_str().unwrap(),
    ]);
    assert!(fs::metadata(&image).unwrap().len() > 100);
    // Default migration targets the current scene version; fitting retains that version.
    let current_scene = root.join("scene-v24.json");
    let fitted_current = root.join("fitted-v24.json");
    success(&[
        "migrate",
        scene.to_str().unwrap(),
        "--output",
        current_scene.to_str().unwrap(),
    ]);
    let original_current = fs::read(&current_scene).unwrap();
    success(&[
        "styles",
        "fit-captions",
        current_scene.to_str().unwrap(),
        layout.to_str().unwrap(),
        request.to_str().unwrap(),
        "--min-size",
        "6",
        "--max-size",
        "40",
        "--steps",
        "17",
        "--output",
        fitted_current.to_str().unwrap(),
    ]);
    let current: serde_json::Value =
        serde_json::from_slice(&fs::read(&fitted_current).unwrap()).unwrap();
    assert_eq!(current["schema_version"], rve_scene::SCHEMA_VERSION);
    assert_eq!(fs::read(&current_scene).unwrap(), original_current);
    let rejected_current = root.join("v24-stale.json");
    assert!(
        !run(&[
            "styles",
            "fit-captions",
            current_scene.to_str().unwrap(),
            layout.to_str().unwrap(),
            stale_path.to_str().unwrap(),
            "--min-size",
            "6",
            "--max-size",
            "40",
            "--output",
            rejected_current.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert!(!rejected_current.exists());
    // A malformed layout cannot publish even an empty destination file.
    fs::write(&layout, b"{\"version\":1,\"version\":1}").unwrap();
    let invalid = root.join("invalid.json");
    assert!(
        !run(&[
            "styles",
            "captions",
            layout.to_str().unwrap(),
            "--output",
            invalid.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert!(!invalid.exists());
    fs::remove_dir_all(root).unwrap();
}
