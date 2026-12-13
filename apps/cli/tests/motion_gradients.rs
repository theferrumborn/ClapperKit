//! Compile gradient motion scenes and inspect actual CPU pixels in memory.
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn linear_and_radial_gradient_paint_renders_and_invalid_input_fails() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = base
        .join(".tmp")
        .join(format!("motion-gradient-{}-{unique}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    // Use existing font bytes; the rendered frames remain in memory.
    fs::copy(
        base.join("examples/collage-cutout/assets/fonts/NotoSans-Regular.ttf"),
        root.join("font.ttf"),
    )
    .unwrap();
    let mut input = json!({
      "format_version":1,"name":"gradient","width":96,"height":48,
      "fps":{"numerator":30,"denominator":1},"background":"#101010",
      "theme":{"text":"#ffffff","accent":"#ff0000","muted":"#00ff00"},
      "font":{"path":"font.ttf","family":"Noto Sans"},
      "variables":[{"id":"end","type":"color","default":"#ffffff"}],
      "bindings":[{"pointer":"/scenes/0/elements/0/gradient/stops/1/color","variable":"end"}],
      "scenes":[{"id":"one","duration_frames":30,"elements":[
        {"id":"linear","kind":"rect","x":0,"y":0,"width":40,"height":40,"start_frame":0,"end_frame":25,
         "animate":[{"property":"x","from":0,"to":8,"start_frame":0,"end_frame":10,"easing":"linear"}],
         "gradient":{"type":"linear","start":[0,0],"end":[40,0],"stops":[{"offset":0,"color":"accent"},{"offset":1,"color":"#ffffff"}]}},
        {"id":"radial","kind":"rect","x":48,"y":0,"width":40,"height":40,
         "gradient":{"type":"radial","center":[20,20],"radius":20,"stops":[{"offset":0,"color":"muted"},{"offset":1,"color":"#000000"}]}}
      ]}]
    });
    let composition = root.join("motion.json");
    let output = root.join("scene.json");
    let vars = root.join("vars.json");
    fs::write(&composition, serde_json::to_vec(&input).unwrap()).unwrap();
    fs::write(&vars, br##"{"end":"#0000ff"}"##).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(args)
            .output()
            .unwrap()
    };
    let result = run(&[
        "motion",
        "compile",
        composition.to_str().unwrap(),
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
    let scene_json: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
    assert_eq!(scene_json["layers"][0]["gradient"]["type"], "linear");
    assert_eq!(scene_json["layers"][1]["gradient"]["type"], "radial");
    let project = rve_project::Project::open(&output).unwrap();
    let mut renderer = rve_render::Renderer::new_with_inputs(
        &project.scene,
        project.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap();
    let frame = renderer.render(&project.scene, 0).unwrap();
    let pixel = |x: usize, y: usize| &frame.rgba[(y * 96 + x) * 4..(y * 96 + x + 1) * 4];
    assert!(pixel(3, 20)[0] > pixel(3, 20)[2]);
    assert!(pixel(36, 20)[2] > pixel(36, 20)[0]);
    assert!(pixel(68, 20)[1] > pixel(49, 20)[1]);
    let moved = renderer.render(&project.scene, 10).unwrap();
    // Translation moves the gradient with the painted shape, not the canvas.
    assert_eq!(
        pixel(3, 20),
        &moved.rgba[(20 * 96 + 11) * 4..(20 * 96 + 12) * 4]
    );
    let after = renderer.render(&project.scene, 25).unwrap();
    assert_eq!(
        &after.rgba[(20 * 96 + 3) * 4..(20 * 96 + 4) * 4],
        &after.rgba[0..4]
    );
    #[cfg(feature = "gpu")]
    if std::env::var_os("RVE_VERIFY_MOTION_GRADIENT_GPU").is_some() {
        // This opt-in check requires a real adapter and compares complete RGBA frames.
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
        let actual = gpu.render(&project.scene, 0).unwrap();
        let maximum = frame
            .rgba
            .iter()
            .zip(&actual.rgba)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        eprintln!("gradient CPU/GPU maximum channel delta: {maximum}");
        assert!(
            maximum <= 3,
            "CPU/GPU maximum channel difference: {maximum}"
        );
    }
    // Removing the binding ensures failures arise from actual gradient admission.
    input.as_object_mut().unwrap().remove("variables");
    input.as_object_mut().unwrap().remove("bindings");
    for (index, gradient) in [
      json!({"type":"linear","start":[0,0],"end":[0,0],"stops":[{"offset":0,"color":"#ff0000"},{"offset":1,"color":"#0000ff"}]}),
      json!({"type":"linear","start":[0,0],"end":[10,0],"stops":[{"offset":0,"color":"#ff0000"},{"offset":0,"color":"#0000ff"}]}),
      json!({"type":"radial","center":[0,0],"radius":0,"stops":[{"offset":0,"color":"#ff0000"},{"offset":1,"color":"#0000ff"}]}),
      json!({"type":"linear","start":[0,0],"end":[10,0],"stops":[{"offset":0,"color":"missing"},{"offset":1,"color":"#0000ff"}]})
    ].into_iter().enumerate() {
        input["scenes"][0]["elements"][0]["gradient"] = gradient;
        fs::write(&composition, serde_json::to_vec(&input).unwrap()).unwrap();
        let bad = root.join(format!("bad-{index}.json"));
        let result = run(&["motion","compile",composition.to_str().unwrap(),"--output",bad.to_str().unwrap()]);
        assert!(!result.status.success(), "invalid gradient {index}");
        assert!(!bad.exists());
    }
}
