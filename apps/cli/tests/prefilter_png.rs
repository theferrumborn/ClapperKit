//! Real CLI static texture prefilter and safe publication checks.
use std::{fs, path::PathBuf, process::Command};

#[test]
fn static_png_prefilter_matches_linear_area_and_does_not_clobber() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "prefilter-cli-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir_all(&root).unwrap();
    let input = root.join("source.png");
    let output = root.join("filtered.png");
    // A 75%-white repeating stripe is a known linear-light average of 225.
    let mut rgba = Vec::new();
    for _ in 0..4 {
        for x in 0..4 {
            let v = if x == 3 { 0 } else { 255 };
            rgba.extend_from_slice(&[v, v, v, 255]);
        }
    }
    rve_render::Frame {
        width: 4,
        height: 4,
        rgba,
    }
    .save_png(&input)
    .unwrap();
    let source = fs::read(&input).unwrap();
    let run = |path: &std::path::Path, factor: &str| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("prefilter-png")
            .arg(&input)
            .arg("--output")
            .arg(path)
            .args(["--factor", factor])
            .output()
            .unwrap()
    };
    let result = run(&output, "4");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let receipt: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(receipt["output_dimensions"], serde_json::json!([1, 1]));
    assert_eq!(
        receipt["scope"],
        "static-asset-prefilter-not-dynamic-minification"
    );
    let result_bytes = fs::read(&output).unwrap();
    let decoded =
        rve_graphics::rasterize_png(&result_bytes, &rve_graphics::PngLimits::default()).unwrap();
    assert_eq!(decoded.rgba, [225, 225, 225, 255]);
    // Existing destinations and source files are never replaced.
    assert!(!run(&output, "4").status.success());
    assert!(!run(&input, "4").status.success());
    assert_eq!(fs::read(&output).unwrap(), result_bytes);
    assert_eq!(fs::read(&input).unwrap(), source);
    let bad = root.join("bad.png");
    assert!(!run(&bad, "3").status.success());
    assert!(!bad.exists());
    fs::remove_dir_all(root).unwrap();
}
