//! Inspection and compilation must resolve fitted assets from the same output root.
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn inspect_uses_prospective_output_root_without_writing() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = base
        .join(".tmp")
        .join(format!("motion-roots-{}-{unique}", std::process::id()));
    let input_dir = root.join("input");
    let output_dir = root.join("output");
    fs::create_dir_all(&input_dir).unwrap();
    fs::create_dir_all(output_dir.join("assets")).unwrap();
    // Reuse a project source; inspection does not synthesize images or video.
    fs::copy(
        base.join("examples/native3d-textured/pattern.png"),
        output_dir.join("assets/pattern.png"),
    )
    .unwrap();
    // Audio-reactive analysis must remain rooted at the composition, not at the output.
    fs::copy(
        base.join("examples/agent-motion-demo/pulse.wav"),
        input_dir.join("pulse.wav"),
    )
    .unwrap();
    let input = input_dir.join("motion.json");
    fs::write(&input, serde_json::to_vec(&json!({
      "format_version":1,"name":"different roots","width":80,"height":60,
      "fps":{"numerator":30,"denominator":1},"background":"#101010",
      "theme":{"text":"#ffffff","accent":"#ffb76b","muted":"#888888"},
      "font":{"path":"assets/font.ttf","family":"Test"},
      "audio":{"path":"pulse.wav"},
      "assets":[{"id":"photo","kind":"png","path":"assets/pattern.png"}],
      "variables":[{"id":"mode","type":"enum","default":"cover","options":["none","cover"]}],
      "bindings":[{"pointer":"/scenes/0/elements/0/fit","variable":"mode"}],
      "scenes":[{"id":"one","duration_frames":2,"elements":[
        {"id":"picture","kind":"image","asset":"photo","fit":"none","x":10,"y":20,"width":40,"height":20,
         "reactive":{"property":"scale_y","amount":0.8}}]}]
    })).unwrap()).unwrap();
    let output = output_dir.join("scene.json");
    let in_str = input.to_str().unwrap();
    let out_str = output.to_str().unwrap();
    let values = input_dir.join("values.json");
    fs::write(&values, br#"{"mode":"none"}"#).unwrap();
    let vars = values.to_str().unwrap();
    // Legacy inspection uses the input directory, where the source is missing.
    assert!(!run(&["motion", "inspect", in_str]).status.success());
    let inspect = run(&[
        "motion",
        "inspect",
        in_str,
        "--output",
        out_str,
        "--variables",
        vars,
    ]);
    assert!(
        inspect.status.success(),
        "{}",
        String::from_utf8_lossy(&inspect.stderr)
    );
    assert!(
        !output.exists(),
        "inspection must never create the prospective scene"
    );
    let report: Value = serde_json::from_slice(&inspect.stdout).unwrap();
    let compiled = run(&[
        "motion",
        "compile",
        in_str,
        "--output",
        out_str,
        "--variables",
        vars,
    ]);
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let bytes = fs::read(&output).unwrap();
    assert_eq!(report["scene_bytes"].as_u64(), Some(bytes.len() as u64));
    rve_scene::parse_scene_bytes(&bytes)
        .unwrap()
        .validate()
        .unwrap();
    let output_scene: Value = serde_json::from_slice(&bytes).unwrap();
    // Identical relative names can resolve to distinct images in each root.
    fs::create_dir_all(input_dir.join("assets")).unwrap();
    fs::copy(
        base.join("examples/collage-cutout/assets/cutout-a.png"),
        input_dir.join("assets/pattern.png"),
    )
    .unwrap();
    let default_inspect = run(&["motion", "inspect", in_str, "--variables", vars]);
    assert!(
        default_inspect.status.success(),
        "{}",
        String::from_utf8_lossy(&default_inspect.stderr)
    );
    let local_output = input_dir.join("local-scene.json");
    let local_compile = run(&[
        "motion",
        "compile",
        in_str,
        "--output",
        local_output.to_str().unwrap(),
        "--variables",
        vars,
    ]);
    assert!(
        local_compile.status.success(),
        "{}",
        String::from_utf8_lossy(&local_compile.stderr)
    );
    let local_bytes = fs::read(local_output).unwrap();
    let local_report: Value = serde_json::from_slice(&default_inspect.stdout).unwrap();
    assert_eq!(
        local_report["scene_bytes"].as_u64(),
        Some(local_bytes.len() as u64)
    );
    let local_scene: Value = serde_json::from_slice(&local_bytes).unwrap();
    assert_eq!(
        output_scene["compositions"][0]["layers"][0]["content"]["width"].as_f64(),
        Some(64.0)
    );
    assert_eq!(
        local_scene["compositions"][0]["layers"][0]["content"]["width"].as_f64(),
        Some(128.0)
    );
    let missing = root.join("missing").join("scene.json");
    assert!(
        !run(&[
            "motion",
            "inspect",
            in_str,
            "--output",
            missing.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert!(!missing.exists());
}
