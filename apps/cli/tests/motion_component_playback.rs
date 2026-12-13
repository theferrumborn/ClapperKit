//! End-to-end component playback offsets with independently moving parent layers.
use serde_json::json;
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn playback_offset_does_not_retime_parent_animation() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = base
        .join(".tmp")
        .join(format!("motion-playback-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::copy(
        base.join("examples/collage-cutout/assets/fonts/NotoSans-Regular.ttf"),
        root.join("font.ttf"),
    )
    .unwrap();
    let mut input = json!({"format_version":1,"name":"playback","width":64,"height":24,
      "fps":{"numerator":30,"denominator":1},"background":"#000000",
      "theme":{"text":"#ffffff","accent":"#ffffff","muted":"#ffffff"},"font":{"path":"font.ttf","family":"Noto Sans"},
      "components":[{"id":"moving","width":32,"height":20,"duration_frames":30,"elements":[
        {"id":"tile","kind":"rect","x":0,"y":0,"width":4,"height":4,"color":"#ffffff",
         "keyframes":[{"property":"x","points":[{"frame":0,"value":0},{"frame":20,"value":20}]}]}]}],
      "scenes":[{"id":"shot","duration_frames":25,"elements":[
        {"id":"instance","kind":"component","component":"moving","x":0,"y":2,"start_frame":5,"end_frame":20,"playback_start_frame":7,
         "keyframes":[{"property":"x","points":[{"frame":5,"value":0},{"frame":15,"value":10}]}]}]}]});
    let source = root.join("motion.json");
    let scene = root.join("scene.json");
    fs::write(&source, serde_json::to_vec(&input).unwrap()).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "motion",
            "compile",
            source.to_str().unwrap(),
            "--output",
            scene.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let project = rve_project::Project::open(&scene).unwrap();
    let mut renderer = rve_render::Renderer::new_with_inputs(
        &project.scene,
        project.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap();
    let before = renderer.render(&project.scene, 4).unwrap();
    let start = renderer.render(&project.scene, 5).unwrap();
    let later = renderer.render(&project.scene, 10).unwrap();
    let red = |frame: &rve_render::Frame, x: usize| frame.rgba[(3 * 64 + x) * 4];
    // At frame 5 the child is at 7 while the parent remains at 0; by frame 10 each advanced by 5.
    assert!(red(&before, 8) < 10 && red(&start, 8) > 200 && red(&start, 18) < 10);
    assert!(red(&later, 18) > 200 && red(&later, 8) < 10);

    #[cfg(feature = "gpu")]
    if std::env::var_os("RVE_VERIFY_COMPONENT_PLAYBACK_GPU").is_some() {
        let mut gpu = rve_render::Renderer::new_with_inputs(
            &project.scene,
            project.render_inputs.clone(),
            rve_render::Backend::Gpu,
        )
        .unwrap();
        eprintln!(
            "GPU adapter: {}",
            gpu.gpu_adapter_info().unwrap_or("unreported")
        );
        for n in [4, 5, 8, 10, 18, 19, 20] {
            let cpu = renderer.render(&project.scene, n).unwrap();
            let actual = gpu.render(&project.scene, n).unwrap();
            let max = cpu
                .rgba
                .iter()
                .zip(&actual.rgba)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            eprintln!("frame {n}: CPU/GPU max channel delta {max}");
            assert!(max <= 3, "frame {n}: CPU/GPU max channel delta {max}");
        }
    }
    let compile = |value: &serde_json::Value, output: &Path| {
        fs::write(&source, serde_json::to_vec(value).unwrap()).unwrap();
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
    };
    // Construct an independent equivalent by shifting child keyframes, not by using the offset compiler.
    input["scenes"][0]["elements"][0]
        .as_object_mut()
        .unwrap()
        .remove("playback_start_frame");
    input["components"][0]["elements"][0]["keyframes"][0]["points"] =
        json!([{"frame":0,"value":7},{"frame":13,"value":20}]);
    let reference_path = root.join("reference.json");
    compile(&input, &reference_path);
    let reference = rve_project::Project::open(&reference_path).unwrap();
    let mut reference_renderer = rve_render::Renderer::new_with_inputs(
        &reference.scene,
        reference.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap();
    for n in [4, 5, 8, 10, 18, 19, 20] {
        assert_eq!(
            renderer.render(&project.scene, n).unwrap().rgba,
            reference_renderer.render(&reference.scene, n).unwrap().rgba,
            "frame {n}"
        );
    }
    // A zero offset must leave the compiled document unchanged.
    let absent = root.join("absent.json");
    let zero = root.join("zero.json");
    compile(&input, &absent);
    input["scenes"][0]["elements"][0]["playback_start_frame"] = json!(0);
    compile(&input, &zero);
    assert_eq!(fs::read(absent).unwrap(), fs::read(zero).unwrap());
}
