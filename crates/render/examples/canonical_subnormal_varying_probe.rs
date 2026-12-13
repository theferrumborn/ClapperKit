//! End-to-end varying subnormal alpha under canonical CPU/Metal rendering.
#[cfg(feature = "gpu-canonical-raster")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use rve_render::{Backend, Renderer, RendererInputs};
    use serde_json::json;

    // One vertex lies below the subnormal cutoff, another above, so both sides render.
    let scene: rve_scene::Scene = serde_json::from_value(
        json!({"schema_version":15,"name":"varying-subnormal-alpha",
      "width":8,"height":8,"fps":{"numerator":30,"denominator":1},"duration_frames":1,
      "background":[0,0,0,0],"fonts":[],"layers":[{"id":"triangle","color":[1,1,1,1],
      "content":{"type":"scene3d","scene":{"width":8,"height":8,"clear_rgba":[0,0,0,0],"samples":"center",
        "meshes":[{"id":"mesh","source":{"type":"indexed","vertices":[
          {"position":[-0.8,-0.8,-2],"normal":[0,0,1],"color":[1,1,1,1e-40]},
          {"position":[0.8,-0.8,-2],"normal":[0,0,1],"color":[1,1,1,1.8e-39]},
          {"position":[0,0.8,-2],"normal":[0,0,1],"color":[1,1,1,3e-40]}],"triangles":[[0,1,2]]}}],
        "materials":[{"id":"green","base_rgba":[0,1,0,1],"alpha":{"type":"mask","cutoff":8e-40},
          "diffuse":1,"specular_rgb":[0,0,0],"shininess":1,"cull":"none"}],
        "objects":[{"id":"object","mesh":"mesh","material":"green",
          "transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
          "animations":{"translation":[],"scale":[],"rotation":[]},"casts_shadow":false,"receives_shadow":false}],
        "camera":{"pose":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1]},"animations":{"translation":[],"rotation":[]},
          "projection":{"type":"orthographic","vertical_span":2},"near":1,"far":9},"ambient_rgb":[1,1,1],"lights":[]}}}]}),
    )?;
    let mut cpu = Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu)?;
    let mut gpu = Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu)?;
    let a = cpu.render(&scene, 0)?;
    let b = gpu.render(&scene, 0)?;
    let visible = a.rgba.chunks_exact(4).filter(|p| p[3] != 0).count();
    let hidden = a.rgba.chunks_exact(4).filter(|p| p[3] == 0).count();
    let different = a.rgba.iter().zip(&b.rgba).filter(|(x, y)| x != y).count();
    println!("visible={visible} hidden={hidden} different_channels={different}");
    assert!(visible > 0 && hidden > 0 && different == 0);
    // Removing the cutoff must alter pixels, proving that masking was exercised.
    let mut control = serde_json::to_value(&scene)?;
    control["layers"][0]["content"]["scene"]["materials"][0]["alpha"]["cutoff"] = json!(0);
    let control: rve_scene::Scene = serde_json::from_value(control)?;
    let unmasked = cpu.render(&control, 0)?;
    assert_ne!(a.rgba, unmasked.rgba);
    Ok(())
}
#[cfg(not(feature = "gpu-canonical-raster"))]
fn main() {
    eprintln!("requires gpu-canonical-raster feature");
}
