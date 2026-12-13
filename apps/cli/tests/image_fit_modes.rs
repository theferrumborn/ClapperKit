//! Real image fitting CLI with existing assets and exclusive output publication.
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn png_and_svg_fit_modes_publish_clipped_scenes_without_overwriting() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = base
        .join(".tmp")
        .join(format!("image-fit-cli-{}-{unique}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    for (name, source, asset_kind, content_kind) in [
        (
            "raster",
            "examples/native3d-textured/pattern.png",
            "png",
            "image",
        ),
        ("vector", "examples/vector-original.svg", "svg", "svg"),
    ] {
        let source_file = format!("source.{asset_kind}");
        // Use existing artwork; no image is synthesized for the test.
        fs::copy(base.join(source), root.join(&source_file)).unwrap();
        let scene = json!({"schema_version":20,"name":"fit CLI","width":100,"height":80,
            "fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0,0,0,0],
            "fonts":[],"assets":[{"id":"photo","kind":asset_kind,"path":source_file}],
            "layers":[{"id":"photo","color":[1,1,1,1],"content":{"type":content_kind,"asset":"photo","width":5,"height":19}}]});
        let input = root.join(format!("{name}.json"));
        let output = root.join(format!("{name}-cover.json"));
        fs::write(&input, serde_json::to_vec(&scene).unwrap()).unwrap();
        let command = if asset_kind == "png" {
            "fit-image-box"
        } else {
            "fit-svg-box"
        };
        let args = [
            command,
            input.to_str().unwrap(),
            "--layer",
            "photo",
            "--x",
            "20",
            "--y",
            "20",
            "--width",
            "40",
            "--height",
            "20",
            "--fit",
            "cover",
            "--output",
            output.to_str().unwrap(),
        ];
        let result = Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let receipt: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(receipt["fit"], "cover");
        let bytes = fs::read(&output).unwrap();
        let document: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(document["layers"][0]["mask"]["content"]["type"], "rect");
        let scene = rve_scene::parse_scene_bytes(&bytes).unwrap();
        scene.validate().unwrap();
        let second = Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(args)
            .output()
            .unwrap();
        assert!(!second.status.success());
        assert_eq!(fs::read(output).unwrap(), bytes);
        if asset_kind == "png" {
            // Exercise every CLI-to-library mapping using the captured 64×64 PNG.
            for (mode, expected) in [
                ("contain", json!([30.0, 20.0, 20.0, 20.0])),
                ("fill", json!([20.0, 20.0, 40.0, 20.0])),
                ("none", json!([8.0, -2.0, 64.0, 64.0])),
                ("scale-down", json!([30.0, 20.0, 20.0, 20.0])),
            ] {
                let output = root.join(format!("{name}-{mode}.json"));
                let result = Command::new(env!("CARGO_BIN_EXE_rve"))
                    .args([
                        command,
                        input.to_str().unwrap(),
                        "--layer",
                        "photo",
                        "--x",
                        "20",
                        "--y",
                        "20",
                        "--width",
                        "40",
                        "--height",
                        "20",
                        "--fit",
                        mode,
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
                let receipt: Value = serde_json::from_slice(&result.stdout).unwrap();
                assert_eq!(receipt["fit"], mode);
                assert_eq!(receipt["fitted_rectangle"], expected);
            }
        }
    }
}
