//! Actual Metal tests compare seeded fields and terminal glass with the CPU reference.
use crate::{Backend, Frame, Renderer, RendererInputs, Scene};
use serde_json::{Value, json};

fn scene(layers: Vec<Value>) -> Scene {
    serde_json::from_value(json!({"schema_version":9,"name":"GPU effect contracts",
        "width":40,"height":32,"fps":{"numerator":60,"denominator":1},
        "duration_frames":16,"seed":18446744073709551000_u64,
        "background":[0.13,0.19,0.23,0.37],"fonts":[],"layers":layers}))
    .unwrap()
}
fn rect() -> Value {
    json!({"id":"shape","content":{"type":"rect","width":20,"height":16},
        "transform":{"x":6,"y":7},"color":[0.76,0.47,0.28,0.7]})
}
fn render(scene: &Scene, backend: Backend, frame: u64) -> Frame {
    let mut renderer =
        Renderer::new_with_inputs(scene, RendererInputs::default(), backend).unwrap();
    let output = renderer.render(scene, frame).unwrap();
    if backend == Backend::Gpu {
        assert!(renderer.gpu_adapter_info().unwrap().contains("Metal"));
        assert_eq!(renderer.gpu.as_ref().unwrap().readback_count(), 1);
    }
    output
}
fn parity(scene: &Scene, frame: u64, tolerance: f32) {
    let cpu = render(scene, Backend::Cpu, frame);
    let gpu = render(scene, Backend::Gpu, frame);
    let mut worst = 0.0_f32;
    for (a, b) in cpu.rgba.chunks_exact(4).zip(gpu.rgba.chunks_exact(4)) {
        worst = worst.max(f32::from(a[3].abs_diff(b[3])));
        for c in 0..3 {
            worst = worst.max(
                (f32::from(a[c]) * f32::from(a[3]) / 255.0
                    - f32::from(b[c]) * f32::from(b[3]) / 255.0)
                    .abs(),
            );
        }
    }
    if worst > tolerance {
        for (i, (a, b)) in cpu
            .rgba
            .chunks_exact(4)
            .zip(gpu.rgba.chunks_exact(4))
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .take(12)
        {
            eprintln!("pixel {} {} cpu {:?} gpu {:?}", i % 40, i / 40, a, b);
        }
    }
    assert!(worst <= tolerance, "alpha-weighted code maximum {worst}");
}

#[test]
fn static_shadow_bloom_seeded_grain_and_displacement_use_actual_metal() {
    let effects = vec![
        json!({"type":"drop_shadow","offset":[-2.25,3.5],"sigma":0,"color":[0.2,0.5,0.9,0.6]}),
        json!({"type":"drop_shadow","offset":[2.25,-1.5],"sigma":1.3,"color":[0.9,0.3,0.2,0.8]}),
        json!({"type":"bloom","threshold":0.18,"knee":0.1,"sigma":0,"intensity":0.6}),
        json!({"type":"bloom","threshold":0.18,"knee":0.1,"sigma":1.3,"intensity":0.6}),
        json!({"type":"grain","amount":0.3,"seed":18446744073709551001_u64,"hold_frames":3,"chromatic":true}),
        json!({"type":"displacement","amplitude_px":[2.2,-1.7],"cell_size_px":5.3,"seed":18446744073709551002_u64,"edge":"transparent"}),
        json!({"type":"displacement","amplitude_px":[-4.2,3.7],"cell_size_px":2.3,"seed":99,"edge":"clamp"}),
        json!({"type":"kernel","kernel":"posterize-linear-v1","parameters":[5]}),
    ];
    for effect in effects {
        let mut layer = rect();
        layer["effects"] = json!([effect]);
        parity(&scene(vec![layer]), 7, 1.1);
    }
}

#[test]
fn metal_liquid_union_glass_mask_and_root_dither_match_reference() {
    let mut panel = rect();
    panel["content"] = json!({"type":"liquid_field","field":{"blobs":[
        {"center":[4,4],"radius":7},{"center":[13,9],"radius":6}],"smoothness":6,"soft_edge":1.5}});
    panel["mask"] = json!({"content":{"type":"liquid_field","field":{"blobs":[
        {"center":[15,14],"radius":11}],"smoothness":0,"soft_edge":1}}});
    panel["backdrop"] = json!({"sigma":1.5,"tint":[0.5,0.7,0.9,0.17],"refraction":{
        "amplitude_px":[2,-1],"cell_size_px":7,"seed":18446744073709551003_u64,"edge":"clamp"}});
    let mut lower = rect();
    lower["id"] = json!("lower");
    lower["color"] = json!([0.4, 0.2, 0.8, 0.6]);
    lower["transform"] = json!({"x":0,"y":0});
    let mut value = scene(vec![lower, panel]);
    value.output = Some(rve_scene::OutputSettings {
        temporal: None,
        pixel_canvas: None,
        dither: Some(rve_scene::OutputDither::OrderedBayer8 {}),
    });
    let mut without_glass = value.clone();
    without_glass.output = None;
    without_glass.layers[1].backdrop = None;
    parity(&without_glass, 5, 1.1);
    parity(&value, 5, 1.1);
    let mut liquid = rect();
    liquid["content"] = json!({"type":"liquid_field","field":{
        "blobs":[{"center":[4,4],"radius":7}],"smoothness":0,"soft_edge":0}});
    liquid["transform"] = json!({"scale_x":1e-38,"scale_y":1e-38});
    parity(&scene(vec![liquid]), 0, 0.0);
}

#[test]
fn glass_replacement_has_no_extra_source_over_alpha() {
    let mut panel = rect();
    panel["content"] = json!({"type":"rect","width":40,"height":32});
    panel["transform"] = json!({});
    panel["color"] = json!([1, 0, 0, 1]);
    panel["backdrop"] = json!({"sigma":0,"tint":[0,0,0,0]});
    let with_glass = scene(vec![panel]);
    let original = scene(vec![]);
    // Transparent lower content remains the same; source alpha only selects the filtered replacement.
    assert_eq!(
        render(&with_glass, Backend::Gpu, 0),
        render(&original, Backend::Gpu, 0)
    );
}

#[test]
fn metal_liquid_tiny_local_geometry_with_large_rig_preserves_visible_radius() {
    let mut layer = rect();
    layer["content"] = json!({"type":"liquid_field","field":{"blobs":[{"center":[0,0],"radius":1e-37}],"smoothness":0,"soft_edge":0}});
    layer["transform"] = json!({"scale_x":100,"scale_y":100});
    layer["rig_attachment"] = json!({"bone":"huge"});
    let mut value = serde_json::to_value(scene(vec![layer])).unwrap();
    value["rig"] = json!({"bones":[
        {"id":"a","rest":{"scale_x":1e9,"scale_y":1e9}},
        {"id":"b","parent":"a","rest":{"scale_x":1e9,"scale_y":1e9}},
        {"id":"c","parent":"b","rest":{"scale_x":1e9,"scale_y":1e9}},
        {"id":"huge","parent":"c","rest":{"scale_x":1e9,"scale_y":1e9}}],"poses":[],"expressions":[],"playback":{"poses":[],"expressions":[]}});
    parity(&serde_json::from_value(value.clone()).unwrap(), 0, 1.1);
    value["layers"][0]["gradient"] = json!({"type":"linear","start":[0,0],"end":[1e-37,0],"stops":[{"offset":0,"color":[1,0,0,1]},{"offset":1,"color":[0,0,1,1]}]});
    parity(&serde_json::from_value(value.clone()).unwrap(), 0, 1.1);
    value["layers"][0]["gradient"]["end"] = json!([1e9, 0]);
    parity(&serde_json::from_value(value).unwrap(), 0, 1.1);
}

#[test]
fn metal_bloom_tiny_threshold_and_knee_follow_canonical_hard_step() {
    for (threshold, knee) in [(0.0, 1e-300), (1e-300, 1e-300), (1e-40, 1e-40), (0.0, 0.0)] {
        let mut layer = rect();
        layer["color"] = json!([0, 0, 0, 0.5]);
        layer["effects"] =
            json!([{"type":"bloom","threshold":threshold,"knee":knee,"sigma":0,"intensity":1}]);
        parity(&scene(vec![layer]), 0, 1.1);
    }
}

#[test]
fn metal_grain_holds_and_shuffled_seeks_keep_both_u64_clock_halves() {
    let mut layer = rect();
    layer["effects"] = json!([{"type":"grain","amount":0.5,"seed":18446744073709551001_u64,"hold_frames":5,"chromatic":true}]);
    let mut value = scene(vec![layer]);
    value.duration_frames = 1_u64 << 55;
    let frame = 5 * (1_u64 << 51) + 1;
    let mut renderer =
        Renderer::new_with_inputs(&value, RendererInputs::default(), Backend::Gpu).unwrap();
    let first = renderer.render(&value, frame).unwrap();
    assert_eq!(first, renderer.render(&value, frame + 1).unwrap());
    let other = renderer.render(&value, frame + 5).unwrap();
    assert_ne!(first, other);
    assert_eq!(first, renderer.render(&value, frame).unwrap());
    assert_ne!(first, renderer.render(&value, 1).unwrap());
    let cpu = render(&value, Backend::Cpu, frame);
    // Interior colors use the same u32 hash despite frame indices beyond f64 exact-integer time.
    assert_eq!(first.rgba, cpu.rgba);
}

#[test]
fn nested_metal_glass_reads_only_its_own_lower_siblings() {
    let mut panel = rect();
    panel["content"] = json!({"type":"rect","width":40,"height":32});
    panel["transform"] = json!({});
    panel["color"] = json!([1, 0, 0, 1]);
    panel["backdrop"] = json!({"sigma":1,"tint":[0,0,0,0]});
    let mut value = serde_json::to_value(scene(vec![json!({"id":"child","color":[1,1,1,1],
        "content":{"type":"composition","composition":"inside"}})]))
    .unwrap();
    value["compositions"] = json!([{"id":"inside","width":40,"height":32,
        "duration_frames":16,"background":[0,0,0,0],"layers":[panel]}]);
    let value: Scene = serde_json::from_value(value).unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&value, RendererInputs::default(), Backend::Gpu).unwrap();
    let actual = renderer.render(&value, 0).unwrap();
    // The child's transparent accumulator must not sample the colored root behind its instance.
    assert_eq!(actual, render(&scene(vec![]), Backend::Gpu, 0));
    assert_eq!(renderer.gpu.as_ref().unwrap().readback_count(), 1);
    assert_eq!(renderer.gpu.as_ref().unwrap().child_target_allocations(), 1);
}

#[test]
fn liquid_dynamic_range_limit_is_the_same_typed_error_before_both_outputs() {
    let mut layer = rect();
    layer["content"] = json!({"type":"liquid_field","field":{"blobs":[{"center":[0,0],"radius":1e-40}],"smoothness":0,"soft_edge":0}});
    layer["transform"] = json!({"scale_x":1e-38,"scale_y":1e-38});
    let value = scene(vec![layer]);
    for backend in [Backend::Cpu, Backend::Gpu] {
        let mut renderer =
            Renderer::new_with_inputs(&value, RendererInputs::default(), backend).unwrap();
        assert!(matches!(
            renderer.render(&value, 0),
            Err(crate::RenderError::LiquidDynamicRange)
        ));
    }
}

#[test]
fn local_gaussians_match_full_passes_after_clipping_and_scratch_reuse() {
    let mut under = rect();
    under["id"] = json!("under");
    under["content"] = json!({"type":"rect","width":93,"height":52});
    under["effects"] = json!([{"type":"blur","sigma":4.0}]);
    let mut top = rect();
    top["animations"] =
        json!([{"property":"x","keyframes":[{"frame":0,"value":-40},{"frame":15,"value":127}]}]);
    let make = || {
        Renderer::new_with_inputs(
            &scene(vec![rect()]),
            RendererInputs::default(),
            Backend::Gpu,
        )
        .unwrap()
    };
    let (mut fast, mut full) = (make(), make());
    full.gpu.as_mut().unwrap().separate_mask_effects = true;
    for content in [
        json!({"type":"circle","radius":7.25}),
        json!({"type":"rect","width":13,"height":21,"radius":4}),
        json!({"type":"vector","shape":{"fill":true,"source":{"type":"inline","path":{"commands":[{"type":"move","to":[0,5]},{"type":"line","to":[18,19]},{"type":"line","to":[3,21]},{"type":"close"}]}}}}),
    ] {
        top["content"] = content;
        // Force top, bottom and offscreen clipping against a dirty scratch plane.
        for (y, effect) in [
            (0.75, json!({"type":"blur","sigma":1.5})),
            (
                43.5,
                json!({"type":"glow","sigma":2.25,"color":[0.9,0.2,0.1,0.7],"intensity":0.8}),
            ),
        ] {
            top["effects"] = json!([effect]);
            top["transform"] = json!({"x":0,"y":y,"rotation_degrees":-17.3,"opacity":0.71});
            let mut doc = scene(vec![under.clone(), top.clone()]);
            doc.width = 101;
            doc.height = 59;
            let before = fast.gpu_profile_counters()["gaussian_pixels_skipped"];
            for frame in [5, 0, 12, 8, 15, 3, 8] {
                let a = fast.render(&doc, frame).unwrap();
                let b = full.render(&doc, frame).unwrap();
                assert_eq!(
                    a.rgba.iter().zip(b.rgba).position(|(x, y)| *x != y),
                    None,
                    "frame {frame}, {top}"
                );
            }
            assert!(fast.gpu_profile_counters()["gaussian_pixels_skipped"] > before);
        }
    }
}

#[test]
fn fused_mask_effects_preserve_edges_order_and_opacity() {
    let mut lower = rect();
    lower["id"] = json!("lower");
    let mut panel = rect();
    panel["transform"] = json!({"x":4.25,"y":2.75,"opacity":0.679,"rotation_degrees":11.2});
    panel["animations"] = json!([{"property":"x","keyframes":[{"frame":0,"value":-4.25},{"frame":15,"value":30.75}]}]);
    panel["effects"] = json!([{"type":"blur","sigma":1.75},{"type":"glow","sigma":1.25,"color":[0.2,0.8,0.3,0.5],"intensity":0.6},{"type":"blur","sigma":0.625}]);
    panel["mask"] = json!({"content":{"type":"circle","radius":9.3},"transform":{"x":14.2,"y":11.6,"opacity":0.752}});
    let make = || {
        Renderer::new_with_inputs(
            &scene(vec![lower.clone(), panel.clone()]),
            RendererInputs::default(),
            Backend::Gpu,
        )
        .unwrap()
    };
    let (mut fused, mut separate) = (make(), make());
    separate.gpu.as_mut().unwrap().separate_mask_effects = true;
    // Reuse both renderers across mask changes and out-of-order seeks.
    for step in 0..6 {
        match step {
            1 => {
                // Exercise the direct blend as well as the fractional-opacity path.
                panel["transform"]["opacity"] = json!(1.0);
                panel["mask"]["invert"] = json!(true);
            }
            2 => {
                panel["mask"]["content"] = json!({"type":"liquid_field","field":{"blobs":[{"center":[8,8],"radius":7}],"smoothness":0,"soft_edge":2}})
            }
            3 => panel["mask"]["transform"]["scale_x"] = json!(0.0),
            4 => {
                panel["mask"]["transform"]["scale_x"] = json!(1.0);
                panel["backdrop"] = json!({"sigma":1.5,"tint":[0.5,0.7,0.9,0.17],"refraction":{"amplitude_px":[1,0.5],"cell_size_px":5,"seed":21,"hold_frames":2,"edge":"clamp"}});
            }
            5 => {
                panel.as_object_mut().unwrap().remove("backdrop");
                panel.as_object_mut().unwrap().remove("mask");
            }
            _ => {}
        }
        let mut current = scene(vec![lower.clone(), panel.clone()]);
        current.width = 71;
        current.height = 43;
        for frame in [0, 7, 15, 3] {
            assert_eq!(
                fused.render(&current, frame).unwrap(),
                separate.render(&current, frame).unwrap(),
                "step {step} frame {frame}"
            );
        }
    }
    let p = fused.gpu_profile_counters();
    assert_eq!(p["direct_blur_passes"], 48);
    assert_eq!(p["direct_glow_passes"], 24);
    assert_eq!(p["fused_mask_passes"], 20);
    assert_eq!(separate.gpu_profile_counters()["fused_mask_passes"], 0);
}
