//! Actual publication, no-clobber and definition font-scope fitting through the CLI.
use serde_json::{Value, json};
use std::{fs, path::PathBuf, process::Command};

fn command(args: &[&str], success: bool) -> Value {
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        result.status.success(),
        success,
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(if success {
        &result.stdout
    } else {
        &result.stderr
    })
    .unwrap()
}

#[test]
fn fit_publishes_new_scene_and_composition_diagnostics_use_owner_fonts() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!("cli-text-box-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("font.ttf"),
        include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let scene = json!({"schema_version":20,"name":"Fit","width":200,"height":140,
        "fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0,0,0,0],
        "fonts":[{"id":"body","path":"font.ttf","family":"Noto Sans"}],"layers":[
        {"id":"title","color":[1,1,1,1],"content":{"type":"text","text":"A title with several words","font":"body","size":48,"max_width":190}}]});
    let input = root.join("scene.json");
    let output = root.join("fitted.json");
    let original = serde_json::to_vec(&scene).unwrap();
    fs::write(&input, &original).unwrap();
    let args = [
        "fit-text-box",
        input.to_str().unwrap(),
        "--layer",
        "title",
        "--x",
        "25",
        "--y",
        "20",
        "--width",
        "130",
        "--height",
        "60",
        "--min-size",
        "8",
        "--max-size",
        "40",
        "--output",
        output.to_str().unwrap(),
    ];
    let report = command(&args, true);
    assert!(report["font_size"].as_f64().unwrap() < 40.0);
    assert!(report.get("composition").is_none());
    assert!(report.get("alignment").is_none());
    assert_eq!(fs::read(&input).unwrap(), original);
    let fitted = fs::read(&output).unwrap();
    command(&args, false);
    assert_eq!(fs::read(&output).unwrap(), fitted);
    let png = root.join("fit.png");
    command(
        &[
            "preview",
            output.to_str().unwrap(),
            "--frame",
            "0",
            "--output",
            png.to_str().unwrap(),
        ],
        true,
    );
    assert!(fs::metadata(png).unwrap().len() > 100);
    let source_arg = input.to_str().unwrap();
    let reserved = root.join(".rve-fit/out.json");
    for destination in [source_arg, reserved.to_str().unwrap()] {
        let mut invalid = args;
        invalid[invalid.len() - 1] = destination;
        command(&invalid, false);
    }
    assert_eq!(fs::read(&input).unwrap(), original);
    assert!(!root.join(".rve-fit").exists());
    // A child-only namespace is valid even when the root explicitly has no fonts.
    let child = json!({"schema_version":20,"name":"Owner font","width":200,"height":140,
        "fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0,0,0,0],
        "fonts":[{"id":"child","path":"font.ttf","family":"Noto Sans"}],"font_scope":[],
        "layers":[{"id":"card-instance","content":{"type":"composition","composition":"card"},"color":[1,1,1,1]}],
        "compositions":[{"id":"card","width":120,"height":90,"duration_frames":2,"background":[0,0,0,0],"font_scope":["child"],
        "layers":[{"id":"child-title","color":[1,1,1,1],"content":{"type":"text","text":"Scoped text","font":"child","size":24,"max_width":130}}]}]});
    fs::write(&input, serde_json::to_vec(&child).unwrap()).unwrap();
    for layout in [false, true] {
        let mut args = vec![
            "text-fit",
            input.to_str().unwrap(),
            "--composition",
            "card",
            "--layer",
            "child-title",
            "--max-height",
            "60",
            "--min-size",
            "8",
            "--max-size",
            "36",
        ];
        if layout {
            args.push("--layout-box");
        }
        assert!(command(&args, true)["candidate"].is_object());
    }
    let composition_output = root.join("composition-fit.json");
    let composition_args = [
        "fit-text-box",
        input.to_str().unwrap(),
        "--composition",
        "card",
        "--layer",
        "child-title",
        "--x",
        "10",
        "--y",
        "8",
        "--width",
        "90",
        "--height",
        "55",
        "--min-size",
        "6",
        "--max-size",
        "36",
        "--horizontal-align",
        "center",
        "--vertical-align",
        "end",
        "--output",
        composition_output.to_str().unwrap(),
    ];
    let report = command(&composition_args, true);
    assert_eq!(report["composition"], "card");
    assert_eq!(
        report["alignment"],
        json!({"horizontal":"center", "vertical":"end"})
    );
    assert!(
        report["scope"]
            .as_str()
            .unwrap()
            .contains("composition-local")
    );
    let fitted = rve_scene::parse_scene_bytes(&fs::read(&composition_output).unwrap()).unwrap();
    assert!(fitted.font_scope.as_ref().unwrap().is_empty());
    assert_eq!(
        fitted.compositions[0].font_scope.as_ref().unwrap(),
        &["child"]
    );
    assert_eq!(fitted.layers[0].id, "card-instance");
    let rve_scene::Content::Text { max_width, .. } = fitted.compositions[0].layers[0].content
    else {
        panic!("text")
    };
    assert_eq!(max_width, 90.0);
    command(&composition_args, false);
    let composition_png = root.join("composition-fit.png");
    command(
        &[
            "preview",
            composition_output.to_str().unwrap(),
            "--frame",
            "0",
            "--output",
            composition_png.to_str().unwrap(),
        ],
        true,
    );
    assert!(fs::metadata(composition_png).unwrap().len() > 100);
    fs::remove_dir_all(root).unwrap();
}
