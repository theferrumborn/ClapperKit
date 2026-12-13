//! Verify real CLI nested-component playback using CPU frame pixels.
use serde_json::json;
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn reusable_nested_instances_have_independent_local_clocks() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = base
        .join(".tmp")
        .join(format!("motion-components-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::copy(
        base.join("examples/collage-cutout/assets/fonts/NotoSans-Regular.ttf"),
        root.join("font.ttf"),
    )
    .unwrap();
    let input = json!({"format_version":1,"name":"components","width":64,"height":24,
      "fps":{"numerator":30,"denominator":1},"background":"#000000",
      "theme":{"text":"#ffffff","accent":"#ffffff","muted":"#ffffff"},
      "font":{"path":"font.ttf","family":"Noto Sans"},
      "components":[{"id":"moving","width":24,"height":20,"duration_frames":12,"elements":[
        {"id":"dot","kind":"rect","x":0,"y":0,"width":4,"height":4,"color":"#ffffff",
         "keyframes":[{"property":"x","points":[{"frame":0,"value":0},{"frame":10,"value":10}]}]}]},
        {"id":"nested","width":24,"height":20,"duration_frames":12,"elements":[
          {"id":"part","kind":"component","component":"moving","x":0,"y":0}]}],
      "scenes":[{"id":"shot","duration_frames":24,"elements":[
        {"id":"first","kind":"component","component":"nested","x":0,"y":2,"start_frame":0,"end_frame":20},
        {"id":"second","kind":"component","component":"nested","x":32,"y":2,"start_frame":5,"end_frame":20}]}]});
    let source = root.join("motion.json");
    let output = root.join("scene.json");
    fs::write(&source, serde_json::to_vec(&input).unwrap()).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "motion",
            "compile",
            source.to_str().unwrap(),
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
    let first = renderer.render(&project.scene, 5).unwrap();
    let later = renderer.render(&project.scene, 10).unwrap();
    let red = |frame: &rve_render::Frame, x: usize| frame.rgba[(3 * 64 + x) * 4];
    // At frame 5 the first instance moved five pixels and the second just began.
    assert!(red(&first, 6) > 200 && red(&first, 33) > 200 && red(&first, 38) < 10);
    assert!(red(&later, 11) > 200 && red(&later, 38) > 200 && red(&later, 33) < 10);
    let after = renderer.render(&project.scene, 12).unwrap();
    assert!(red(&after, 11) < 10 && red(&after, 40) > 200);
}
