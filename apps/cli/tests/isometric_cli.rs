//! The isometric preparation command publishes an exclusive Compiler1 source.

use std::{fs, path::Path, process::Command};

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn isometric_cli_prepares_compilable_sources_without_overwrite() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!("isometric-cli-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let input = root.join("layout.json");
    let definition = root.join("recipe.json");
    let request = root.join("request.json");
    let output = root.join("scene.json");
    fs::write(
        &input,
        include_bytes!("../../../examples/isometric-recipes/terrace.layout.json"),
    )
    .unwrap();
    fs::write(
        &request,
        include_bytes!("../../../examples/isometric-recipes/terrace.request.json"),
    )
    .unwrap();
    let args = [
        "styles",
        "isometric",
        input.to_str().unwrap(),
        "--output",
        definition.to_str().unwrap(),
    ];
    let prepared = run(&args);
    assert!(
        prepared.status.success(),
        "{}",
        String::from_utf8_lossy(&prepared.stderr)
    );
    let bytes = fs::read(&definition).unwrap();
    assert!(!run(&args).status.success());
    assert_eq!(fs::read(&definition).unwrap(), bytes);
    // An output alias cannot replace the layout, and reserved storage is rejected.
    let layout_before = fs::read(&input).unwrap();
    assert!(
        !run(&[
            "styles",
            "isometric",
            input.to_str().unwrap(),
            "--output",
            input.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert_eq!(fs::read(&input).unwrap(), layout_before);
    let reserved = root.join(".rve").join("recipe.json");
    assert!(
        !run(&[
            "styles",
            "isometric",
            input.to_str().unwrap(),
            "--output",
            reserved.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert!(!root.join(".rve").exists());
    let compiled = run(&[
        "styles",
        "compile",
        definition.to_str().unwrap(),
        request.to_str().unwrap(),
        "--output",
        output.to_str().unwrap(),
    ]);
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    // Current scene versions require the exact public parser.
    let scene = rve_scene::parse_scene_bytes(&fs::read(&output).unwrap()).unwrap();
    assert_eq!(scene.layers.len(), 6);
    // Version 2 dispatches to the new type while preserving the original v1 recipe bytes.
    assert_eq!(
        bytes,
        include_bytes!("../../../examples/isometric-recipes/terrace.recipe.json")
    );
    fs::write(
        &input,
        include_bytes!("../../../examples/isometric-recipes/assembly.layout.json"),
    )
    .unwrap();
    fs::write(
        &request,
        include_bytes!("../../../examples/isometric-recipes/assembly-a.request.json"),
    )
    .unwrap();
    let definition_v2 = root.join("recipe-v2.json");
    let output_v2 = root.join("scene-v2.json");
    let prepared = run(&[
        "styles",
        "isometric",
        input.to_str().unwrap(),
        "--output",
        definition_v2.to_str().unwrap(),
    ]);
    assert!(
        prepared.status.success(),
        "{}",
        String::from_utf8_lossy(&prepared.stderr)
    );
    let compiled = run(&[
        "styles",
        "compile",
        definition_v2.to_str().unwrap(),
        request.to_str().unwrap(),
        "--output",
        output_v2.to_str().unwrap(),
    ]);
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    // Parse the generated scene with the same exact path as the editor.
    let scene = rve_scene::parse_scene_bytes(&fs::read(&output_v2).unwrap()).unwrap();
    assert_eq!(scene.layers.len(), 6);
    assert_eq!(scene.layers[0].animations.len(), 1);
    // Version 3 uses the same public preparation/compile commands for both aspect ratios.
    for (index, (layout, data)) in [
        (
            include_bytes!("../../../examples/isometric-recipes/fitted-landscape.layout.json")
                .as_slice(),
            include_bytes!("../../../examples/isometric-recipes/fitted-landscape.request.json")
                .as_slice(),
        ),
        (
            include_bytes!("../../../examples/isometric-recipes/fitted-portrait.layout.json")
                .as_slice(),
            include_bytes!("../../../examples/isometric-recipes/fitted-portrait.request.json")
                .as_slice(),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        fs::write(&input, layout).unwrap();
        fs::write(&request, data).unwrap();
        let fitted = root.join(format!("fitted-{index}.recipe.json"));
        let fitted_scene = root.join(format!("fitted-{index}.scene.json"));
        let result = run(&[
            "styles",
            "isometric",
            input.to_str().unwrap(),
            "--output",
            fitted.to_str().unwrap(),
        ]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let result = run(&[
            "styles",
            "compile",
            fitted.to_str().unwrap(),
            request.to_str().unwrap(),
            "--output",
            fitted_scene.to_str().unwrap(),
        ]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let preview = root.join(format!("fitted-{index}.png"));
        let result = run(&[
            "preview",
            fitted_scene.to_str().unwrap(),
            "--frame",
            "40",
            "--backend",
            "cpu",
            "--no-cache",
            "--output",
            preview.to_str().unwrap(),
        ]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(fs::metadata(preview).unwrap().len() > 100);
        let value: serde_json::Value =
            serde_json::from_slice(&fs::read(fitted_scene).unwrap()).unwrap();
        assert_eq!(value["width"], if index == 0 { 640 } else { 360 });
    }
    // A zero-height fitting interior fails before publishing a recipe.
    let mut invalid_fit: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../../examples/isometric-recipes/fitted-landscape.layout.json"
    ))
    .unwrap();
    invalid_fit["fit"]["padding"] = serde_json::json!(180);
    fs::write(&input, serde_json::to_vec(&invalid_fit).unwrap()).unwrap();
    let invalid_fit_output = root.join("invalid-fit.json");
    assert!(
        !run(&[
            "styles",
            "isometric",
            input.to_str().unwrap(),
            "--output",
            invalid_fit_output.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert!(!invalid_fit_output.exists());
    // A duplicate version must not be normalized by intermediate Value parsing.
    fs::write(&input, br#"{"version":1,"version":2,"blocks":[]}"#).unwrap();
    let duplicate = root.join("duplicate.json");
    assert!(
        !run(&[
            "styles",
            "isometric",
            input.to_str().unwrap(),
            "--output",
            duplicate.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert!(!duplicate.exists());
    // Invalid geometry must fail without publishing an output file.
    fs::write(
        &input,
        br#"{"version":1,"blocks":[{"x":0,"y":0,"width":0,"depth":1,"height":1,"lift":0}]}"#,
    )
    .unwrap();
    let rejected = root.join("rejected.json");
    assert!(
        !run(&[
            "styles",
            "isometric",
            input.to_str().unwrap(),
            "--output",
            rejected.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert!(!rejected.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn labeled_isometric_cli_produces_editable_scene_and_preview() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!("isometric-label-cli-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::create_dir_all(root.join("assets/fonts")).unwrap();
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/isometric-recipes/assets/fonts/NotoSans-Regular.ttf"),
        root.join("assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let layout = root.join("layout.json");
    let request = root.join("request.json");
    let recipe = root.join("recipe.json");
    let scene = root.join("scene.json");
    let preview = root.join("preview.png");
    fs::write(
        &layout,
        include_bytes!("../../../examples/isometric-recipes/labeled.layout.json"),
    )
    .unwrap();
    fs::write(
        &request,
        include_bytes!("../../../examples/isometric-recipes/labeled.request.json"),
    )
    .unwrap();
    for args in [
        vec![
            "styles",
            "isometric",
            layout.to_str().unwrap(),
            "--output",
            recipe.to_str().unwrap(),
        ],
        vec![
            "styles",
            "compile",
            recipe.to_str().unwrap(),
            request.to_str().unwrap(),
            "--output",
            scene.to_str().unwrap(),
        ],
        vec![
            "preview",
            scene.to_str().unwrap(),
            "--frame",
            "70",
            "--no-cache",
            "--backend",
            "cpu",
            "--output",
            preview.to_str().unwrap(),
        ],
    ] {
        let result = run(&args);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    let value: serde_json::Value = serde_json::from_slice(&fs::read(&scene).unwrap()).unwrap();
    assert_eq!(
        (value["width"].as_u64(), value["height"].as_u64()),
        (Some(1920), Some(1080))
    );
    // The compiled scene retains actual text layers for subsequent editing.
    assert!(
        value["layers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|layer| layer["content"]["text"] == "Building in layers")
    );
    assert!(fs::metadata(preview).unwrap().len() > 100);
    // A label with opacity-only timing can be fitted without losing its animation.
    let fitted = root.join("fitted-text.json");
    let result = run(&[
        "fit-text-box",
        scene.to_str().unwrap(),
        "--layer",
        "r.labeled.label-1",
        "--x",
        "140",
        "--y",
        "220",
        "--width",
        "490",
        "--height",
        "180",
        "--min-size",
        "28",
        "--max-size",
        "68",
        "--output",
        fitted.to_str().unwrap(),
    ]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let fitted_value: serde_json::Value =
        serde_json::from_slice(&fs::read(fitted).unwrap()).unwrap();
    let label = fitted_value["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|layer| layer["id"] == "r.labeled.label-1")
        .unwrap();
    assert_eq!(label["animations"][0]["property"], "opacity");
    fs::remove_dir_all(root).unwrap();
}
