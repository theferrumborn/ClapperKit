//! Real CLI compilation with scene-local, half-open element windows.
use serde_json::json;
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn scene_local_window_controls_visibility_and_explicit_motion() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = base
        .join(".tmp")
        .join(format!("motion-window-{}-{unique}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let input = root.join("motion.json");
    let output = root.join("scene.json");
    let mut source = json!({
      "format_version":1,"name":"windows","width":100,"height":60,
      "fps":{"numerator":30,"denominator":1},"background":"#101010",
      "theme":{"text":"#ffffff","accent":"#ffb76b","muted":"#888888"},
      "font":{"path":"font.ttf","family":"Test"},
      "variables":[{"id":"appear","type":"number","default":3}],
      "bindings":[{"pointer":"/scenes/1/elements/0/start_frame","variable":"appear"}],
      "scenes":[
        {"id":"first","duration_frames":30,"elements":[{"id":"a","kind":"rect","x":0,"y":0,"width":5,"height":5}]},
        {"id":"second","duration_frames":30,"elements":[{"id":"b","kind":"rect","x":0,"y":0,"width":5,"height":5,
          "start_frame":5,"end_frame":25,"enter":{"kind":"fade","duration_frames":3,"easing":"linear"},
          "exit":{"kind":"fade","duration_frames":3,"easing":"linear"},
          "keyframes":[{"property":"x","points":[{"frame":5,"value":0},{"frame":15,"value":20}]}]}]}]
    });
    fs::write(&input, serde_json::to_vec(&source).unwrap()).unwrap();
    let variables = root.join("variables.json");
    fs::write(&variables, br#"{"appear":5}"#).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(args)
            .output()
            .unwrap()
    };
    let args = [
        "motion",
        "compile",
        input.to_str().unwrap(),
        "--output",
        output.to_str().unwrap(),
        "--variables",
        variables.to_str().unwrap(),
    ];
    let result = run(&args);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let scene = rve_scene::parse_scene_bytes(&fs::read(&output).unwrap()).unwrap();
    scene.validate().unwrap();
    assert!(scene.evaluate_tree(34).unwrap().layers.is_empty());
    assert_eq!(scene.evaluate_tree(35).unwrap().layers.len(), 1);
    assert_eq!(scene.evaluate_tree(54).unwrap().layers.len(), 1);
    assert!(scene.evaluate_tree(55).unwrap().layers.is_empty());
    let b = &scene.layers[1];
    assert_eq!(b.evaluated_transform(35).opacity, 0.0);
    assert_eq!(b.evaluated_transform(38).opacity, 1.0);
    assert_eq!(b.evaluated_transform(40).x, 10.0);
    // Invalid windows must reach window validation rather than a stale binding.
    source.as_object_mut().unwrap().remove("variables");
    source.as_object_mut().unwrap().remove("bindings");
    for (index, (start, end)) in [(5, 5), (26, 25), (0, 31)].into_iter().enumerate() {
        source["scenes"][1]["elements"][0]["start_frame"] = json!(start);
        source["scenes"][1]["elements"][0]["end_frame"] = json!(end);
        fs::write(&input, serde_json::to_vec(&source).unwrap()).unwrap();
        let bad = root.join(format!("bad-{index}.json"));
        let result = run(&[
            "motion",
            "compile",
            input.to_str().unwrap(),
            "--output",
            bad.to_str().unwrap(),
        ]);
        assert!(!result.status.success());
        assert!(!bad.exists());
    }
    source["scenes"][1]["elements"][0]["start_frame"] = json!(5);
    source["scenes"][1]["elements"][0]["end_frame"] = json!(10);
    fs::write(&input, serde_json::to_vec(&source).unwrap()).unwrap();
    let overlap = root.join("overlap.json");
    let result = run(&[
        "motion",
        "compile",
        input.to_str().unwrap(),
        "--output",
        overlap.to_str().unwrap(),
    ]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("overlap"));
    assert!(!overlap.exists());
}

#[test]
fn fitted_image_is_visible_for_its_window() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = base
        .join(".tmp")
        .join(format!("motion-window-fit-{}-{unique}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    // Copy existing source assets; no image or video is generated.
    fs::copy(
        base.join("examples/native3d-textured/pattern.png"),
        root.join("source.png"),
    )
    .unwrap();
    fs::copy(
        base.join("examples/collage-cutout/assets/fonts/NotoSans-Regular.ttf"),
        root.join("font.ttf"),
    )
    .unwrap();
    let input = root.join("motion.json");
    let output = root.join("scene.json");
    fs::write(&input, serde_json::to_vec(&json!({
      "format_version":1,"name":"window fit","width":64,"height":48,
      "fps":{"numerator":30,"denominator":1},"background":"#101010",
      "theme":{"text":"#ffffff","accent":"#ffb76b","muted":"#888888"},
      "font":{"path":"font.ttf","family":"Noto Sans"},
      "assets":[{"id":"photo","kind":"png","path":"source.png"}],
      "scenes":[{"id":"one","duration_frames":30,"elements":[
        {"id":"image","kind":"image","asset":"photo","fit":"cover","x":10,"y":10,"width":40,"height":20,"start_frame":5,"end_frame":15}
      ]}]
    })).unwrap()).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "motion",
            "compile",
            input.to_str().unwrap(),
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
    let project = rve_project::Project::open(&output).unwrap();
    let mut renderer = rve_render::Renderer::new_with_inputs(
        &project.scene,
        project.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap();
    let before = renderer.render(&project.scene, 4).unwrap();
    let first = renderer.render(&project.scene, 5).unwrap();
    let last = renderer.render(&project.scene, 14).unwrap();
    let after = renderer.render(&project.scene, 15).unwrap();
    assert_eq!(before.rgba, after.rgba);
    assert_ne!(before.rgba, first.rgba);
    assert_eq!(first.rgba, last.rgba);
}
