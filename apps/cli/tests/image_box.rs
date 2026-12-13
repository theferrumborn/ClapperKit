//! Real image placement command publishes exclusively and preserves source aspect.
use serde_json::{Value, json};
use std::{fs, path::PathBuf, process::Command};

#[test]
fn fit_indexed_image_box_keeps_palette_and_publishes() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!("indexed-image-box-cli-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("source.png"),
        include_bytes!("../../../examples/pixel-workshop/assets/alternate-rover-0-pose-0.png"),
    )
    .unwrap();
    let palette = json!({"type":"embedded","cycle":{"start":2,"length":4,
        "rate_hz":{"numerator":15,"denominator":1},"phase_offset":0,
        "direction":"forward","clock":"owner"}});
    let scene = json!({"schema_version":20,"name":"indexed image","width":100,"height":80,
        "fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0,0,0,0],
        "fonts":[],"assets":[{"id":"p","kind":"png","path":"source.png"}],
        "layers":[{"id":"photo","color":[1,1,1,1],"content":{"type":"indexed_image",
        "asset":"p","width":3,"height":17,"palette":palette}}]});
    fs::write(root.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("fit-image-box")
            .arg(root.join("scene.json"))
            .args([
                "--layer", "photo", "--x", "10", "--y", "10", "--width", "60", "--height", "40",
                "--output",
            ])
            .arg(root.join("fit.json"))
            .output()
            .unwrap()
    };
    let result = run();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let receipt: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(receipt["source_size"], json!([32, 32]));
    assert_eq!(receipt["fitted_rectangle"], json!([20.0, 10.0, 40.0, 40.0]));
    let bytes = fs::read(root.join("fit.json")).unwrap();
    let fitted: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(fitted["layers"][0]["content"]["type"], "indexed_image");
    assert_eq!(fitted["layers"][0]["content"]["palette"], palette);
    // Publishing an existing output must fail without changing it.
    assert!(!run().status.success());
    assert_eq!(fs::read(root.join("fit.json")).unwrap(), bytes);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn fit_indexed_image_box_rejects_incompatible_palettes_without_publication() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "indexed-image-box-invalid-cli-{}",
            std::process::id()
        ));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("source.png"),
        include_bytes!("../../../examples/pixel-workshop/assets/alternate-rover-0-pose-0.png"),
    )
    .unwrap();
    let mut scene = json!({"schema_version":20,"name":"indexed image","width":100,"height":80,
        "fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0,0,0,0],
        "fonts":[],"assets":[{"id":"p","kind":"png","path":"source.png"}],
        "layers":[{"id":"photo","color":[1,1,1,1],"content":{"type":"indexed_image",
        "asset":"p","width":3,"height":17}}]});
    let invalid = [
        (
            "short",
            json!({"type":"override","palette":{"colors":[[0,0,0,0],[255,0,0,255]]}}),
        ),
        (
            "cycle",
            json!({"type":"embedded","cycle":{"start":8,"length":2,
            "rate_hz":{"numerator":30,"denominator":1},"phase_offset":0,
            "direction":"forward","clock":"owner"}}),
        ),
    ];
    for (name, palette) in invalid {
        scene["layers"][0]["content"]["palette"] = palette;
        fs::write(root.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
        let output = root.join(format!("{name}.json"));
        // The scene is structurally valid; its source-dependent palette is the failing condition.
        let validated = Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("validate")
            .arg(root.join("scene.json"))
            .output()
            .unwrap();
        assert!(
            validated.status.success(),
            "{}",
            String::from_utf8_lossy(&validated.stderr)
        );
        // The command must not publish a scene that its indexed renderer cannot prepare.
        let result = Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("fit-image-box")
            .arg(root.join("scene.json"))
            .args([
                "--layer", "photo", "--x", "10", "--y", "10", "--width", "60", "--height", "40",
                "--output",
            ])
            .arg(&output)
            .output()
            .unwrap();
        assert!(
            !result.status.success(),
            "invalid {name} palette was accepted"
        );
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.contains(if name == "short" {
            "override palette length"
        } else {
            "cycle exceeds source palette"
        }));
        assert!(!output.exists());
    }
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn fit_image_box_uses_png_aspect_and_never_clobbers() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!("image-box-cli-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    rve_render::Frame {
        width: 8,
        height: 4,
        rgba: [20, 40, 80, 255].repeat(32),
    }
    .save_png(root.join("source.png"))
    .unwrap();
    let scene = json!({"schema_version":20,"name":"image","width":100,"height":80,"fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0,0,0,0],
      "fonts":[],"assets":[{"id":"p","kind":"png","path":"source.png"}],"layers":[{"id":"photo","color":[1,1,1,1],"content":{"type":"image","asset":"p","width":3,"height":17}}]});
    fs::write(root.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
    let call = |output: &str, width: &str| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("fit-image-box")
            .arg(root.join("scene.json"))
            .args([
                "--layer", "photo", "--x", "10", "--y", "10", "--width", width, "--height", "60",
                "--output",
            ])
            .arg(root.join(output))
            .output()
            .unwrap()
    };
    let result = call("fit.json", "60");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let receipt: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(receipt["source_size"], json!([8, 4]));
    assert_eq!(receipt["fitted_rectangle"], json!([10.0, 25.0, 60.0, 30.0]));
    let bytes = fs::read(root.join("fit.json")).unwrap();
    assert!(!call("fit.json", "60").status.success());
    assert_eq!(fs::read(root.join("fit.json")).unwrap(), bytes);
    assert!(!call("invalid.json", "200").status.success());
    assert!(!root.join("invalid.json").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn fit_svg_box_preserves_fractional_viewport_and_never_clobbers() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!("svg-box-cli-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("source.svg"),
        br##"<svg xmlns="http://www.w3.org/2000/svg" width="8.5" height="4.25"><rect width="8.5" height="4.25" fill="#ff0000"/></svg>"##).unwrap();
    let scene = json!({"schema_version":20,"name":"svg","width":100,"height":80,
        "fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0,0,0,0],
        "fonts":[],"assets":[{"id":"p","kind":"svg","path":"source.svg"}],
        "layers":[{"id":"art","color":[1,1,1,1],"content":{"type":"svg","asset":"p","width":3,"height":17}}]});
    fs::write(root.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
    let call = |output: &str, width: &str| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("fit-svg-box")
            .arg(root.join("scene.json"))
            .args([
                "--layer", "art", "--x", "10", "--y", "10", "--width", width, "--height", "60",
                "--output",
            ])
            .arg(root.join(output))
            .output()
            .unwrap()
    };
    let result = call("fit.json", "60");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let receipt: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(receipt["source_viewport"], json!([8.5, 4.25]));
    assert_eq!(receipt["fitted_rectangle"], json!([10.0, 25.0, 60.0, 30.0]));
    let bytes = fs::read(root.join("fit.json")).unwrap();
    // Existing output and invalid boxes must not alter or publish scenes.
    assert!(!call("fit.json", "60").status.success());
    assert_eq!(fs::read(root.join("fit.json")).unwrap(), bytes);
    assert!(!call("invalid.json", "200").status.success());
    assert!(!root.join("invalid.json").exists());
    fs::remove_dir_all(root).unwrap();
}
