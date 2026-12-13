//! Exercise real CLI compilation and the current scene transform evaluator.
use serde_json::json;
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
fn multiple_scene_local_keyframes_are_evaluated_and_invalid_tracks_fail() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = base
        .join(".tmp")
        .join(format!("motion-keyframes-{}-{unique}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let input = root.join("motion.json");
    let output = root.join("scene.json");
    let mut source = json!({
      "format_version":1,"name":"keyframes","width":100,"height":60,
      "fps":{"numerator":30,"denominator":1},"background":"#101010",
      "theme":{"text":"#ffffff","accent":"#ffb76b","muted":"#888888"},
      "font":{"path":"font.ttf","family":"Test"},
      "variables":[{"id":"end_x","type":"number","default":20}],
      "bindings":[{"pointer":"/scenes/1/elements/0/keyframes/0/points/2/value","variable":"end_x"}],
      "scenes":[
        {"id":"first","duration_frames":30,"elements":[{"id":"first-box","kind":"rect","x":0,"y":0,"width":5,"height":5}]},
        {"id":"second","duration_frames":30,"elements":[{"id":"box","kind":"rect","x":0,"y":0,"width":5,"height":5,
          "keyframes":[{"property":"x","points":[{"frame":0,"value":0,"easing":"linear"},
          {"frame":10,"value":10,"easing":"step"},{"frame":20,"value":20,"easing":"linear"}]}]}]}]
    });
    fs::write(&input, serde_json::to_vec(&source).unwrap()).unwrap();
    let vars = root.join("vars.json");
    fs::write(&vars, br#"{"end_x":30}"#).unwrap();
    let result = run(&[
        "motion",
        "compile",
        input.to_str().unwrap(),
        "--output",
        output.to_str().unwrap(),
        "--variables",
        vars.to_str().unwrap(),
    ]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let scene = rve_scene::parse_scene_bytes(&fs::read(&output).unwrap()).unwrap();
    scene.validate().unwrap();
    let layer = &scene.layers[1];
    // Keys are local to scene 2, but the renderer evaluates absolute frames.
    assert_eq!(layer.evaluated_transform(35).x, 5.0);
    assert_eq!(layer.evaluated_transform(45).x, 10.0);
    assert_eq!(layer.evaluated_transform(50).x, 30.0);
    // Remove the binding before negative cases so failures exercise track validation.
    source.as_object_mut().unwrap().remove("variables");
    source.as_object_mut().unwrap().remove("bindings");
    for (index, points) in [
        json!([]),
        json!([{"frame":10,"value":0},{"frame":10,"value":1}]),
        json!([{"frame":20,"value":0},{"frame":10,"value":1}]),
        json!([{"frame":31,"value":0}]),
        json!([{"frame":0,"value":0,"easing":"unsupported"}]),
    ]
    .into_iter()
    .enumerate()
    {
        source["scenes"][1]["elements"][0]["keyframes"][0]["points"] = points;
        fs::write(&input, serde_json::to_vec(&source).unwrap()).unwrap();
        let bad = root.join(format!("bad-{index}.json"));
        let result = run(&[
            "motion",
            "compile",
            input.to_str().unwrap(),
            "--output",
            bad.to_str().unwrap(),
        ]);
        assert!(!result.status.success(), "invalid track {index} must fail");
        assert!(
            !bad.exists(),
            "invalid track {index} must not publish a scene"
        );
    }
}

#[test]
fn fitted_image_preserves_multikeyframe_scale() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = base
        .join(".tmp")
        .join(format!("motion-fit-keys-{}-{unique}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    // Reuse an existing source PNG; this test creates no imagery.
    fs::copy(
        base.join("examples/native3d-textured/pattern.png"),
        root.join("source.png"),
    )
    .unwrap();
    let input = root.join("motion.json");
    let output = root.join("scene.json");
    fs::write(&input, serde_json::to_vec(&json!({
      "format_version":1,"name":"fit keys","width":100,"height":60,
      "fps":{"numerator":30,"denominator":1},"background":"#101010",
      "theme":{"text":"#ffffff","accent":"#ffb76b","muted":"#888888"},
      "font":{"path":"font.ttf","family":"Test"},
      "assets":[{"id":"photo","kind":"png","path":"source.png"}],
      "scenes":[{"id":"one","duration_frames":30,"elements":[
        {"id":"image","kind":"image","asset":"photo","fit":"cover","x":10,"y":10,"width":40.5,"height":20,
         "keyframes":[{"property":"scale_x","points":[{"frame":0,"value":1},{"frame":10,"value":2},{"frame":20,"value":1}]}]}
      ]}]
    })).unwrap()).unwrap();
    let result = run(&[
        "motion",
        "compile",
        input.to_str().unwrap(),
        "--output",
        output.to_str().unwrap(),
    ]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let scene = rve_scene::parse_scene_bytes(&fs::read(output).unwrap()).unwrap();
    scene.validate().unwrap();
    let layer = &scene.layers[0];
    let correction = 40.5 / 41.0;
    assert!((layer.evaluated_transform(5).scale_x - 1.5 * correction).abs() < 1e-6);
    assert!((layer.evaluated_transform(15).scale_x - 1.5 * correction).abs() < 1e-6);
    assert!((layer.evaluated_transform(20).scale_x - correction).abs() < 1e-6);
}
