use super::*;
use serde_json::{Value, json};

fn scene(layers: Vec<Value>, assets: Vec<Value>) -> Scene {
    serde_json::from_value(json!({"schema_version":2,"name":"linear reference","width":32,"height":32,"fps":{"numerator":30,"denominator":1},"duration_frames":20,"background":[0.0,0.0,0.0,0.0],"fonts":[],"assets":assets,"layers":layers})).unwrap()
}
fn rect(id: &str, color: [f32; 4]) -> Value {
    json!({"id":id,"content":{"type":"rect","width":16.0,"height":16.0},"color":color})
}
fn render(scene: &Scene, inputs: RendererInputs, backend: Backend, frame: u64) -> Frame {
    Renderer::new_with_inputs(scene, inputs, backend)
        .unwrap()
        .render(scene, frame)
        .unwrap()
}
fn pixel(frame: &Frame, x: u32, y: u32) -> &[u8] {
    let offset = (y * frame.width + x) as usize * 4;
    &frame.rgba[offset..offset + 4]
}
fn png_bytes(color: [u8; 4]) -> Arc<[u8]> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&color).unwrap();
        writer.finish().unwrap();
    }
    Arc::from(bytes)
}
fn png_scene() -> (Scene, RendererInputs) {
    let scene = scene(
        vec![
            json!({"id":"image","content":{"type":"image","asset":"png","width":16.0,"height":16.0},"color":[1.0,1.0,1.0,1.0]}),
        ],
        vec![json!({"id":"png","path":"missing-on-disk.png","kind":"png"})],
    );
    let mut inputs = RendererInputs::default();
    inputs
        .asset_bytes
        .insert("png".to_owned(), png_bytes([128, 0, 0, 128]));
    (scene, inputs)
}

#[test]
fn snapshot_png_is_linearized_without_path_reopen_or_alpha_fringes() {
    let (scene, inputs) = png_scene();
    let frame = render(&scene, inputs, Backend::Cpu, 0);
    assert_eq!(pixel(&frame, 8, 8), [128, 0, 0, 128]);
    assert_eq!(pixel(&frame, 0, 0), [128, 0, 0, 128]);
    assert_eq!(pixel(&frame, 20, 20), [0, 0, 0, 0]);
}

#[test]
fn svg_snapshot_is_aspect_fitted_and_unpremultiplied_before_linearization() {
    let scene = scene(
        vec![
            json!({"id":"svg","content":{"type":"svg","asset":"svg","width":16.0,"height":16.0},"color":[1.0,1.0,1.0,1.0]}),
        ],
        vec![json!({"id":"svg","path":"missing-on-disk.svg","kind":"svg"})],
    );
    let mut inputs = RendererInputs::default();
    inputs.asset_bytes.insert("svg".to_owned(),Arc::from(&br##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="4"><rect width="8" height="4" fill="#4080c0" fill-opacity="0.5"/></svg>"##[..]));
    let frame = render(&scene, inputs, Backend::Cpu, 0);
    assert_eq!(pixel(&frame, 8, 1), [0, 0, 0, 0]);
    let actual = pixel(&frame, 8, 8);
    for (actual, expected) in actual.iter().zip([64_u8, 128, 192, 128]) {
        assert!(actual.abs_diff(expected) <= 1);
    }
}

#[test]
fn mask_is_global_and_inversion_occurs_after_mask_opacity() {
    let mut layer = rect("masked", [1.0; 4]);
    layer["transform"] = json!({"x":8.0});
    layer["mask"] = json!({"content":{"type":"rect","width":12.0,"height":16.0},"transform":{"opacity":0.25},"invert":true});
    let scene = scene(vec![layer], vec![]);
    let frame = render(&scene, RendererInputs::default(), Backend::Cpu, 0);
    assert_eq!(pixel(&frame, 10, 8), [255, 255, 255, 191]);
    assert_eq!(pixel(&frame, 18, 8), [255, 255, 255, 255]);
}

#[test]
fn gradient_interpolation_and_layer_opacity_are_applied_once() {
    let mut layer = rect("gradient", [1.0; 4]);
    layer["transform"] = json!({"opacity":0.5});
    layer["gradient"] = json!({"type":"linear","start":[0.5,0.0],"end":[2.5,0.0],"stops":[{"offset":0.0,"color":[1.0,0.0,0.0,0.0]},{"offset":1.0,"color":[0.0,0.0,1.0,1.0]}]});
    let scene = scene(vec![layer], vec![]);
    let frame = render(&scene, RendererInputs::default(), Backend::Cpu, 0);
    assert_eq!(pixel(&frame, 1, 4), [0, 0, 255, 64]);
}

#[test]
fn sigma_zero_is_identity_and_glow_is_behind_then_clipped_by_mask() {
    let baseline = scene(vec![rect("rect", [0.0, 0.0, 1.0, 0.5])], vec![]);
    let original = render(&baseline, RendererInputs::default(), Backend::Cpu, 0);
    let mut identity = baseline.clone();
    identity.layers[0].effects = vec![
        rve_scene::Effect::Blur { sigma: 0.0 },
        rve_scene::Effect::Glow {
            sigma: 0.0,
            color: [1.0, 0.0, 0.0, 1.0],
            intensity: 3.0,
        },
    ];
    assert_eq!(
        original,
        render(&identity, RendererInputs::default(), Backend::Cpu, 0)
    );
    let mut layer = rect("glow", [0.0, 0.0, 1.0, 1.0]);
    layer["content"] = json!({"type":"rect","width":8.0,"height":8.0});
    layer["transform"] = json!({"x":8.0,"y":8.0});
    layer["effects"] =
        json!([{"type":"glow","sigma":2.0,"color":[1.0,0.0,0.0,1.0],"intensity":1.0}]);
    layer["mask"] = json!({"content":{"type":"rect","width":16.0,"height":32.0}});
    let scene = scene(vec![layer], vec![]);
    let frame = render(&scene, RendererInputs::default(), Backend::Cpu, 0);
    assert_eq!(pixel(&frame, 10, 10), [0, 0, 255, 255]);
    assert!(pixel(&frame, 6, 10)[0] > 200 && pixel(&frame, 6, 10)[3] > 0);
    assert_eq!(pixel(&frame, 17, 10), [0, 0, 0, 0]);
}

#[test]
fn decoded_assets_and_animated_masks_are_random_access() {
    let (mut scene, inputs) = png_scene();
    scene.layers[0].effects = vec![rve_scene::Effect::Blur { sigma: 1.0 }];
    let mut mask: rve_scene::Mask=serde_json::from_value(json!({"content":{"type":"circle","radius":7.0},"transform":{"x":8.0,"y":8.0},"animations":[{"property":"x","keyframes":[{"frame":0,"value":4.0},{"frame":19,"value":20.0}]}]})).unwrap();
    mask.invert = false;
    scene.layers[0].mask = Some(mask);
    let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Cpu).unwrap();
    let first = renderer.render(&scene, 4).unwrap();
    let other = renderer.render(&scene, 17).unwrap();
    assert_ne!(first, other);
    assert_eq!(first, renderer.render(&scene, 4).unwrap());
}

#[test]
fn input_debug_summarizes_payload_and_missing_snapshot_is_rejected() {
    let mut inputs = RendererInputs::default();
    inputs.asset_bytes.insert(
        "payload".to_owned(),
        Arc::from("TOP_SECRET".repeat(1000).into_bytes()),
    );
    let debug = format!("{inputs:?}");
    assert!(debug.contains("10000") && !debug.contains("TOP_SECRET"));
    let (scene, _) = png_scene();
    assert!(matches!(
        Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu),
        Err(RenderError::InputSnapshot(_))
    ));
}

#[test]
fn ordered_effects_change_the_result_when_reversed() {
    let mut layer = rect("ordered", [0.0, 0.0, 1.0, 0.7]);
    layer["content"] = json!({"type":"rect","width":4.0,"height":4.0});
    layer["transform"] = json!({"x":12.0,"y":12.0});
    let mut first = scene(vec![layer], vec![]);
    first.layers[0].effects = vec![
        rve_scene::Effect::Blur { sigma: 2.0 },
        rve_scene::Effect::Glow {
            sigma: 1.0,
            color: [1.0, 0.0, 0.0, 1.0],
            intensity: 2.0,
        },
    ];
    let mut reversed = first.clone();
    reversed.layers[0].effects.reverse();
    assert_ne!(
        render(&first, RendererInputs::default(), Backend::Cpu, 0),
        render(&reversed, RendererInputs::default(), Backend::Cpu, 0)
    );
}

#[test]
fn convex_pixel_coverage_conserves_affine_area_and_clips_frame_edges() {
    for scale_x in [1.2, -1.2] {
        let mut layer = rect("area", [1.0; 4]);
        layer["content"] = json!({"type":"rect","width":7.3,"height":5.6});
        layer["transform"] =
            json!({"x":16.0,"y":8.0,"scale_x":scale_x,"scale_y":0.7,"rotation_degrees":23.0});
        let frame = render(
            &scene(vec![layer], vec![]),
            RendererInputs::default(),
            Backend::Cpu,
            0,
        );
        let area = frame
            .rgba
            .chunks_exact(4)
            .map(|pixel| f64::from(pixel[3]) / 255.0)
            .sum::<f64>();
        assert!((area - 7.3 * 5.6 * 1.2 * 0.7).abs() < 0.1, "area {area}");
    }
    let mut layer = rect("clipped", [1.0; 4]);
    layer["content"] = json!({"type":"rect","width":7.0,"height":5.0});
    layer["transform"] = json!({"x":-3.25,"y":-2.5});
    let frame = render(
        &scene(vec![layer], vec![]),
        RendererInputs::default(),
        Backend::Cpu,
        0,
    );
    let area = frame
        .rgba
        .chunks_exact(4)
        .map(|pixel| f64::from(pixel[3]) / 255.0)
        .sum::<f64>();
    assert!((area - 3.75 * 2.5).abs() < 0.02);
}

#[test]
fn excessive_geometry_precision_work_is_bounded() {
    let mut layer = rect("geometry-budget", [1.0; 4]);
    layer["content"] = json!({"type":"circle","radius":1_000_000_000.0});
    let scene = scene(vec![layer], vec![]);
    let mut renderer =
        Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu).unwrap();
    assert!(matches!(
        renderer.render(&scene, 0),
        Err(RenderError::ResourceLimit(_))
    ));
}

#[test]
fn intermediate_memory_and_filter_work_fail_before_large_allocations() {
    let mut bounded = scene(vec![rect("budget", [1.0; 4])], vec![]);
    bounded.width = 4096;
    bounded.height = 4096;
    bounded.layers[0].effects = vec![rve_scene::Effect::Blur { sigma: 0.1 }];
    let mut renderer =
        Renderer::new_with_inputs(&bounded, RendererInputs::default(), Backend::Cpu).unwrap();
    assert!(matches!(
        renderer.render(&bounded, 0),
        Err(RenderError::ResourceLimit(_))
    ));
    bounded.layers[0].effects = vec![rve_scene::Effect::Blur { sigma: 64.0 }];
    assert!(matches!(
        Renderer::new_with_inputs(&bounded, RendererInputs::default(), Backend::Cpu),
        Err(RenderError::Validation(_))
    ));
}

#[cfg(all(feature = "gpu", target_os = "macos"))]
#[test]
fn actual_metal_rejects_over_budget_pool_then_recovers_on_small_frame() {
    let mut bounded = scene(vec![rect("budget", [1.0; 4])], vec![]);
    bounded.width = 4096;
    bounded.height = 4096;
    bounded.layers[0].effects = vec![rve_scene::Effect::Blur { sigma: 0.1 }];
    let mut renderer =
        Renderer::new_with_inputs(&bounded, RendererInputs::default(), Backend::Gpu).unwrap();
    assert!(matches!(
        renderer.render(&bounded, 0),
        Err(RenderError::ResourceLimit(_))
    ));
    bounded.width = 32;
    bounded.height = 32;
    assert!(
        renderer
            .render(&bounded, 0)
            .unwrap()
            .rgba
            .chunks_exact(4)
            .any(|pixel| pixel[3] > 0)
    );
}

#[cfg(all(feature = "gpu", target_os = "macos"))]
#[test]
fn actual_metal_rounded_corner_matches_independent_circle_coverage() {
    let mut layer = rect("corner", [1.0; 4]);
    layer["content"] = json!({"type":"rect","width":296.0,"height":156.0,"radius":16.0});
    layer["transform"] = json!({"x":12.0,"y":12.0});
    let mut scene = scene(vec![layer], vec![]);
    scene.width = 320;
    scene.height = 180;
    let cpu = render(&scene, RendererInputs::default(), Backend::Cpu, 0);
    let gpu = render(&scene, RendererInputs::default(), Backend::Gpu, 0);
    let cpu_alpha = pixel(&cpu, 13, 21)[3];
    let gpu_alpha = pixel(&gpu, 13, 21)[3];
    eprintln!("Rounded corner referencecoverage≈157.28/255; CPU={cpu_alpha}, Metal={gpu_alpha}");
    // Independent 1000x1000 subpixel integration of this radius-16 quarter circle gives 0.616782.
    assert!((f64::from(cpu_alpha) - 157.28).abs() < 5.0);
    assert!((f64::from(gpu_alpha) - 157.28).abs() < 5.0);
    let cpu_axis = pixel(&cpu, 12, 26)[3];
    let gpu_axis = pixel(&gpu, 12, 26)[3];
    // A second independent quarter-circle integration gives 0.926895 at local pixel (0,14).
    eprintln!("Near-axis referencecoverage≈236.36/255; CPU={cpu_axis}, Metal={gpu_axis}");
    assert!((f64::from(cpu_axis) - 236.36).abs() < 5.0);
    assert!((f64::from(gpu_axis) - 236.36).abs() < 5.0);
    let mut partial = rect("partial", [1.0; 4]);
    partial["transform"] = json!({"x":0.5});
    let scene = super::v2_tests::scene(vec![partial], vec![]);
    let frame = render(&scene, RendererInputs::default(), Backend::Gpu, 0);
    // Fractional straight-edge coverage is applied once; squaring 0.5 would incorrectly produce alpha 64.
    assert_eq!(pixel(&frame, 0, 4)[3], 128);
}

#[cfg(all(feature = "gpu", target_os = "macos"))]
#[test]
fn actual_metal_svg_and_exact_gradient_mask_math() {
    let svg = scene(
        vec![
            json!({"id":"svg","content":{"type":"svg","asset":"svg","width":16.0,"height":16.0},"color":[1.0,1.0,1.0,1.0]}),
        ],
        vec![json!({"id":"svg","path":"never-opened.svg","kind":"svg"})],
    );
    let mut inputs = RendererInputs::default();
    inputs.asset_bytes.insert("svg".to_owned(),Arc::from(&br##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="4"><rect width="8" height="4" fill="#4080c0" fill-opacity="0.5"/></svg>"##[..]));
    let mut gpu = Renderer::new_with_inputs(&svg, inputs.clone(), Backend::Gpu).unwrap();
    let actual = gpu.render(&svg, 0).unwrap();
    let reference = render(&svg, inputs, Backend::Cpu, 0);
    assert_eq!(actual, reference);
    assert_eq!(pixel(&actual, 8, 1), [0, 0, 0, 0]);
    for (value, expected) in pixel(&actual, 8, 8).iter().zip([64_u8, 128, 192, 128]) {
        assert!(value.abs_diff(expected) <= 1);
    }
    let mut mask = rect("mask", [1.0; 4]);
    mask["transform"] = json!({"x":8.0});
    mask["mask"] = json!({"content":{"type":"rect","width":12.0,"height":16.0},"transform":{"opacity":0.25},"invert":true});
    let mut next = scene(vec![mask], vec![]);
    next.assets = svg.assets.clone();
    let actual = gpu.render(&next, 0).unwrap();
    assert_eq!(pixel(&actual, 10, 8), [255, 255, 255, 191]);
    assert_eq!(pixel(&actual, 18, 8), [255, 255, 255, 255]);
    let mut gradient = rect("gradient", [1.0; 4]);
    gradient["transform"] = json!({"opacity":0.5});
    gradient["gradient"] = json!({"type":"linear","start":[0.5,0.0],"end":[2.5,0.0],"stops":[{"offset":0.0,"color":[1.0,0.0,0.0,0.0]},{"offset":1.0,"color":[0.0,0.0,1.0,1.0]}]});
    let mut next = scene(vec![gradient], vec![]);
    next.assets = svg.assets.clone();
    let actual = gpu.render(&next, 0).unwrap();
    assert_eq!(pixel(&actual, 1, 4), [0, 0, 255, 64]);
}

#[cfg(all(feature = "gpu", target_os = "macos"))]
#[test]
fn actual_metal_blur_impulse_is_symmetric_and_conserves_quantized_energy() {
    let mut layer = rect("impulse", [1.0; 4]);
    layer["content"] = json!({"type":"rect","width":1.0,"height":1.0});
    layer["transform"] = json!({"x":16.0,"y":16.0});
    layer["effects"] = json!([{"type":"blur","sigma":1.0}]);
    let scene = scene(vec![layer], vec![]);
    let frame = render(&scene, RendererInputs::default(), Backend::Gpu, 0);
    let reference = render(&scene, RendererInputs::default(), Backend::Cpu, 0);
    let energy = frame
        .rgba
        .chunks_exact(4)
        .map(|pixel| f64::from(pixel[3]) / 255.0)
        .sum::<f64>();
    eprintln!("Metal quantized blur impulse alpha energy: {energy}");
    assert!((energy - 1.0).abs() < 0.04);
    for distance in 0..=3 {
        assert_eq!(
            pixel(&frame, 16 + distance, 16)[3],
            pixel(&frame, 16 - distance, 16)[3]
        );
        assert_eq!(
            pixel(&frame, 16, 16 + distance)[3],
            pixel(&frame, 16, 16 - distance)[3]
        );
    }
    assert!(
        frame
            .rgba
            .iter()
            .zip(&reference.rgba)
            .all(|(gpu, cpu)| gpu.abs_diff(*cpu) <= 1)
    );
}

#[cfg(all(feature = "gpu", target_os = "macos"))]
#[test]
fn actual_metal_v2_assets_gradients_filters_and_masks_match_cpu() {
    let (mut scene, inputs) = png_scene();
    scene.layers[0].gradient=Some(serde_json::from_value(json!({"type":"radial","center":[8.0,8.0],"radius":12.0,"stops":[{"offset":0.0,"color":[1.0,1.0,1.0,1.0]},{"offset":1.0,"color":[0.0,0.4,1.0,0.2]}]})).unwrap());
    scene.layers[0].effects = vec![
        rve_scene::Effect::Glow {
            sigma: 1.5,
            color: [0.0, 0.4, 1.0, 0.8],
            intensity: 1.2,
        },
        rve_scene::Effect::Blur { sigma: 0.5 },
    ];
    scene.layers[0].mask=Some(serde_json::from_value(json!({"content":{"type":"circle","radius":10.0},"transform":{"x":9.0,"y":9.0,"opacity":0.7},"invert":false})).unwrap());
    let reference = render(&scene, inputs.clone(), Backend::Cpu, 0);
    let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Gpu).unwrap();
    let actual = renderer.render(&scene, 0).unwrap();
    let mean = reference
        .rgba
        .iter()
        .zip(&actual.rgba)
        .map(|(a, b)| f64::from(a.abs_diff(*b)))
        .sum::<f64>()
        / reference.rgba.len() as f64;
    eprintln!("CPU/Metal v2 asset/gradient/effects/mask mean RGBA difference: {mean}");
    assert!(mean < 1.5);
    assert_eq!(actual, renderer.render(&scene, 10).unwrap());
}
