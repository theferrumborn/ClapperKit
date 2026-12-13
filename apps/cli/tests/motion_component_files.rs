//! Verify CLI imports external reusable definitions with root-relative paths and parameters.
use serde_json::json;
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn imported_component_parameters_work_with_separate_output_root() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = base
        .join(".tmp")
        .join(format!("motion-files-{}-{nonce}", std::process::id()));
    let src = root.join("source");
    let out = root.join("output");
    fs::create_dir_all(src.join("components")).unwrap();
    fs::create_dir_all(&out).unwrap();
    fs::copy(
        base.join("examples/collage-cutout/assets/fonts/NotoSans-Regular.ttf"),
        out.join("font.ttf"),
    )
    .unwrap();
    let badge = json!({"components":[{"id":"badge","width":20,"height":20,"duration_frames":20,
      "variables":[{"id":"paint","type":"color","default":"#ffffff"}],"bindings":[{"pointer":"/elements/0/color","variable":"paint"}],
      "elements":[{"id":"box","kind":"rect","x":0,"y":0,"width":16,"height":16,"color":"#ffffff"}]}]});
    fs::write(
        src.join("components/badge.json"),
        serde_json::to_vec(&badge).unwrap(),
    )
    .unwrap();
    fs::write(
        src.join("components/library.json"),
        br#"{"component_files":["components/badge.json"],"components":[]}"#,
    )
    .unwrap();
    let input = json!({"format_version":1,"name":"external","width":64,"height":24,"fps":{"numerator":30,"denominator":1},
      "background":"#000000","theme":{"text":"#ffffff","accent":"#ffffff","muted":"#ffffff"},"font":{"path":"font.ttf","family":"Noto Sans"},
      "component_files":["components/library.json"],"scenes":[{"id":"shot","duration_frames":20,"elements":[
      {"id":"left","kind":"component","component":"badge","x":0,"y":0,"params":{"paint":"#ff0000"}},
      {"id":"right","kind":"component","component":"badge","x":32,"y":0,"params":{"paint":"#0000ff"}}]}]});
    let source = src.join("motion.json");
    let scene = out.join("scene.json");
    fs::write(&source, serde_json::to_vec(&input).unwrap()).unwrap();
    let command = |action: &str| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .args([
                "motion",
                action,
                source.to_str().unwrap(),
                "--output",
                scene.to_str().unwrap(),
            ])
            .output()
            .unwrap()
    };
    let inspect = command("inspect");
    assert!(
        inspect.status.success(),
        "{}",
        String::from_utf8_lossy(&inspect.stderr)
    );
    assert!(!scene.exists());
    let compile = command("compile");
    assert!(
        compile.status.success(),
        "{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let project = rve_project::Project::open(&scene).unwrap();
    let mut renderer = rve_render::Renderer::new_with_inputs(
        &project.scene,
        project.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap();
    let frame = renderer.render(&project.scene, 0).unwrap();
    let pixel = |x: usize| &frame.rgba[(8 * 64 + x) * 4..(8 * 64 + x + 1) * 4];
    // Imported definitions retain independent instance parameters.
    assert!(pixel(8)[0] > 200 && pixel(8)[2] < 10);
    assert!(pixel(40)[2] > 200 && pixel(40)[0] < 10);
    let first = fs::read(&scene).unwrap();
    assert!(command("compile").status.success());
    assert_eq!(first, fs::read(&scene).unwrap());
}
