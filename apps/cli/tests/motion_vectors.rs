//! Exercise native vector authoring through the actual motion CLI and CPU renderer.
use serde_json::json;
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn vector_reveal_renders_on_layer_local_clock_and_invalid_shape_is_rejected() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = base
        .join(".tmp")
        .join(format!("motion-vector-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::copy(
        base.join("examples/collage-cutout/assets/fonts/NotoSans-Regular.ttf"),
        root.join("font.ttf"),
    )
    .unwrap();
    let mut input = json!({
        "format_version":1,"name":"vector","width":64,"height":32,
        "fps":{"numerator":30,"denominator":1},"background":"#000000",
        "theme":{"text":"#ffffff","accent":"#ffffff","muted":"#ffffff"},
        "font":{"path":"font.ttf","family":"Noto Sans"},
        "scenes":[{"id":"one","duration_frames":30,"elements":[{
            "id":"line","kind":"vector","x":4,"y":10,"start_frame":5,"end_frame":28,"color":"#ffffff",
            "shape":{"source":{"type":"inline","path":{"commands":[
                {"type":"move","to":[0,0]},{"type":"line","to":[50,0]}
            ]}},"fill":false,"stroke":{"width":4},"reveal":{"keyframes":[
                {"frame":0,"range":{"start":0,"end":0}},
                {"frame":20,"range":{"start":0,"end":1}}
            ]}}
        }]}]
    });
    let source = root.join("motion.json");
    let output = root.join("scene.json");
    fs::write(&source, serde_json::to_vec(&input).unwrap()).unwrap();
    let run = |target: &Path| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .args([
                "motion",
                "compile",
                source.to_str().unwrap(),
                "--output",
                target.to_str().unwrap(),
            ])
            .output()
            .unwrap()
    };
    let result = run(&output);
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
    let first = renderer.render(&project.scene, 5).unwrap();
    let middle = renderer.render(&project.scene, 15).unwrap();
    let end = renderer.render(&project.scene, 25).unwrap();
    let red = |frame: &rve_render::Frame, x: usize| frame.rgba[(10 * 64 + x) * 4];
    // The path grows relative to the layer start rather than the scene origin.
    assert!(red(&first, 14) < 10);
    assert!(red(&middle, 14) > 200 && red(&middle, 44) < 10);
    assert!(red(&end, 44) > 200);
    input["scenes"][0]["elements"][0]["shape"]["stroke"]["width"] = json!(-1);
    fs::write(&source, serde_json::to_vec(&input).unwrap()).unwrap();
    let bad = root.join("invalid.json");
    assert!(!run(&bad).status.success());
    assert!(!bad.exists());
}
