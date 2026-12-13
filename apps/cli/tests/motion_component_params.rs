//! Test per-instance typed component parameters through the real CLI and CPU renderer.
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn parameterized_nested_components_render_independently_and_reject_bad_values() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = base
        .join(".tmp")
        .join(format!("motion-params-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::copy(
        base.join("examples/collage-cutout/assets/fonts/NotoSans-Regular.ttf"),
        root.join("font.ttf"),
    )
    .unwrap();
    let mut input = json!({"format_version":1,"name":"params","width":64,"height":24,"fps":{"numerator":30,"denominator":1},
      "background":"#000000","theme":{"text":"#ffffff","accent":"#ffffff","muted":"#ffffff"},"font":{"path":"font.ttf","family":"Noto Sans"},
      "components":[
        {"id":"badge","width":20,"height":20,"duration_frames":20,"variables":[{"id":"paint","type":"color","default":"#ffffff"}],
         "bindings":[{"pointer":"/elements/0/color","variable":"paint"}],"elements":[{"id":"tile","kind":"rect","x":0,"y":0,"width":16,"height":16,"color":"#ffffff"}]},
        {"id":"wrapper","width":20,"height":20,"duration_frames":20,"variables":[{"id":"tint","type":"color","default":"#ffffff"}],
         "bindings":[{"pointer":"/elements/0/params/paint","variable":"tint"}],"elements":[{"id":"nested","kind":"component","component":"badge","x":0,"y":0,"params":{"paint":"#ffffff"}}]}],
      "scenes":[{"id":"shot","duration_frames":20,"elements":[
        {"id":"a","kind":"component","component":"wrapper","x":0,"y":0,"params":{"tint":"#ff0000"}},
        {"id":"b","kind":"component","component":"wrapper","x":32,"y":0,"params":{"tint":"#0000ff"}}]}]});
    let source = root.join("motion.json");
    let out = root.join("scene.json");
    let out2 = root.join("scene2.json");
    let write = |value: &Value| fs::write(&source, serde_json::to_vec(value).unwrap()).unwrap();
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
    write(&input);
    for target in [&out, &out2] {
        let r = run(target);
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    }
    assert_eq!(fs::read(&out).unwrap(), fs::read(&out2).unwrap());
    let project = rve_project::Project::open(&out).unwrap();
    let mut renderer = rve_render::Renderer::new_with_inputs(
        &project.scene,
        project.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap();
    let frame = renderer.render(&project.scene, 0).unwrap();
    let pixel = |x: usize| &frame.rgba[(8 * 64 + x) * 4..(8 * 64 + x + 1) * 4];
    // Different parameters of one shared definition must not bleed between instances.
    assert!(pixel(8)[0] > 200 && pixel(8)[2] < 10);
    assert!(pixel(40)[2] > 200 && pixel(40)[0] < 10);
    input["scenes"][0]["elements"][0]["params"]["tint"] = json!(17);
    write(&input);
    let bad = root.join("bad.json");
    assert!(!run(&bad).status.success());
    assert!(!bad.exists());
}
