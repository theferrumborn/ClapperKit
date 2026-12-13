use super::*;
use rve_scene::ResourceLimits;
use serde_json::{Value, json};

fn square(x: f64, y: f64, width: f64, reverse: bool) -> Vec<Value> {
    let mut points = [
        [x, y],
        [x + width, y],
        [x + width, y + width],
        [x, y + width],
    ];
    if reverse {
        points.reverse();
    }
    let mut result = vec![json!({"type":"move","to":points[0]})];
    result.extend(points[1..].iter().map(|to| json!({"type":"line","to":to})));
    result.push(json!({"type":"close"}));
    result
}
fn inline(commands: Vec<Value>, rule: &str) -> Value {
    json!({"type":"inline","path":{"commands":commands,"fill_rule":rule}})
}
fn shape(source: Value) -> Value {
    json!({"source":source})
}
fn ring(rule: &str, reverse: bool) -> Value {
    let mut commands = square(2.0, 2.0, 24.0, false);
    commands.extend(square(8.0, 8.0, 12.0, reverse));
    shape(inline(commands, rule))
}
fn line() -> Value {
    shape(inline(
        vec![
            json!({"type":"move","to":[6,12]}),
            json!({"type":"line","to":[26,12]}),
        ],
        "non_zero",
    ))
}
fn make_layer(shape: Value) -> Value {
    json!({"id":"vector","content":{"type":"vector","shape":shape},"color":[1,1,1,1]})
}
fn make_scene(layer: Value) -> Scene {
    serde_json::from_value(json!({"schema_version":4,"name":"vector numeric","width":32,"height":32,
    "fps":{"numerator":60,"denominator":1},"duration_frames":16,"background":[0,0,0,0],"fonts":[],"layers":[layer]})).unwrap()
}
fn renderer(scene: &Scene, backend: Backend) -> Renderer {
    Renderer::new_with_inputs(scene, RendererInputs::default(), backend).unwrap()
}
fn alpha(frame: &Frame, x: u32, y: u32) -> u8 {
    frame.rgba[((y * frame.width + x) * 4 + 3) as usize]
}

fn assert_ring(frame: &Frame, hole: bool) {
    // Independent integer rectangles give exact interior/exterior samples, including same-winding parity holes.
    assert_eq!(alpha(frame, 1, 12), 0);
    assert_eq!(alpha(frame, 3, 12), 255);
    assert_eq!(alpha(frame, 12, 12), if hole { 0 } else { 255 });
    assert_eq!(alpha(frame, 27, 12), 0);
}
#[test]
fn vector_cpu_fills_preserve_concavity_holes_fill_rules_and_open_closure() {
    for (rule, reverse, hole) in [
        ("non_zero", false, false),
        ("non_zero", true, true),
        ("even_odd", false, true),
        ("even_odd", true, true),
    ] {
        let scene = make_scene(make_layer(ring(rule, reverse)));
        let frame = renderer(&scene, Backend::Cpu).render(&scene, 0).unwrap();
        assert_ring(&frame, hole);
    }
    let commands = vec![
        json!({"type":"move","to":[2,2]}),
        json!({"type":"line","to":[26,2]}),
        json!({"type":"line","to":[26,8]}),
        json!({"type":"line","to":[8,8]}),
        json!({"type":"line","to":[8,26]}),
        json!({"type":"line","to":[2,26]}),
    ];
    let scene = make_scene(make_layer(shape(inline(commands, "non_zero"))));
    let frame = renderer(&scene, Backend::Cpu).render(&scene, 0).unwrap();
    assert_eq!(alpha(&frame, 4, 20), 255);
    assert_eq!(alpha(&frame, 20, 4), 255);
    assert_eq!(alpha(&frame, 20, 20), 0);
}
// Exact circle integral over pixel [3,4]×[9,10], cap center (6,12), radius3.
fn circle_corner_alpha() -> u8 {
    let primitive = |x: f64| 0.5 * (x * (9.0 - x * x).sqrt() + 9.0 * (x / 3.0).asin());
    let a = -5.0_f64.sqrt();
    let b = -2.0;
    quantize((primitive(b) - primitive(a) - 2.0 * (b - a)) as f32)
}
#[test]
fn vector_cpu_caps_joins_dash_reveal_and_fill_stroke_opacity_have_analytic_samples() {
    for (cap, corner) in [
        ("butt", 0),
        ("round", circle_corner_alpha()),
        ("square", 255),
    ] {
        let mut shape = line();
        shape["fill"] = json!(false);
        shape["stroke"] = json!({"width":6,"line_cap":cap});
        let scene = make_scene(make_layer(shape));
        let frame = renderer(&scene, Backend::Cpu).render(&scene, 0).unwrap();
        assert_eq!(alpha(&frame, 3, 9), corner, "{cap}");
        assert_eq!(
            alpha(&frame, 4, 11),
            if cap == "butt" { 0 } else { 255 },
            "{cap}"
        );
        assert_eq!(alpha(&frame, 12, 12), 255);
    }
    for (join, corner) in [("miter", 255), ("bevel", 0), ("round", 0)] {
        let mut shape = shape(inline(
            vec![
                json!({"type":"move","to":[6,12]}),
                json!({"type":"line","to":[18,12]}),
                json!({"type":"line","to":[18,24]}),
            ],
            "non_zero",
        ));
        shape["fill"] = json!(false);
        shape["stroke"] = json!({"width":8,"line_join":join});
        let scene = make_scene(make_layer(shape));
        let frame = renderer(&scene, Backend::Cpu).render(&scene, 0).unwrap();
        assert_eq!(alpha(&frame, 21, 8), corner, "{join}");
    }
    let mut shape = line();
    shape["fill"] = json!(false);
    shape["stroke"] = json!({"width":2,"dash_array":[4,4]});
    shape["reveal"] = json!({"keyframes":[{"frame":0,"range":{"start":0.25,"end":0.75}}]});
    let scene = make_scene(make_layer(shape));
    let frame = renderer(&scene, Backend::Cpu).render(&scene, 0).unwrap();
    for (x, a) in [(6, 0), (10, 0), (14, 255), (17, 255), (18, 0), (21, 0)] {
        assert_eq!(alpha(&frame, x, 12), a, "x={x}");
    }
    let mut shape = ring("even_odd", false);
    shape["stroke"] = json!({"width":2});
    let mut layer = make_layer(shape);
    layer["color"] = json!([1, 1, 1, 0.5]);
    layer["transform"] = json!({"opacity":0.5});
    let scene = make_scene(layer);
    let frame = renderer(&scene, Backend::Cpu).render(&scene, 0).unwrap();
    assert_eq!(alpha(&frame, 2, 12), 64);
    assert_eq!(alpha(&frame, 7, 12), 64);
    assert_eq!(alpha(&frame, 12, 12), 0);
}
fn morph_shape() -> Value {
    let mut shape = shape(inline(square(2.0, 8.0, 8.0, false), "non_zero"));
    shape["morph"] = json!({"target":inline(square(14.0,8.0,8.0,false),"non_zero"),"keyframes":[{"frame":0,"progress":0},{"frame":8,"progress":1}]});
    shape
}
#[test]
fn vector_cpu_morph_reveal_local_clocks_random_seeks_and_geometry_cache_are_deterministic() {
    let mut layer = make_layer(morph_shape());
    layer["start_frame"] = json!(4);
    let scene = make_scene(layer);
    let mut cpu = renderer(&scene, Backend::Cpu);
    let middle = cpu.render(&scene, 8).unwrap();
    assert_eq!(alpha(&middle, 8, 10), 255);
    assert_eq!(alpha(&middle, 7, 10), 0);
    assert_eq!(alpha(&middle, 16, 10), 0);
    for frame in [4, 15, 8, 6, 8] {
        let actual = cpu.render(&scene, frame).unwrap();
        if frame == 8 {
            assert_eq!(actual, middle);
        }
    }
    let Content::Vector { shape } = &scene.layers[0].content else {
        unreachable!()
    };
    let affine = Affine::new(&Transform::default()).unwrap();
    let a = cpu
        .vectors
        .get(&cpu.inputs, "vector", shape, affine, 4)
        .unwrap();
    let b = cpu
        .vectors
        .get(&cpu.inputs, "vector", shape, affine, 4)
        .unwrap();
    assert!(Arc::ptr_eq(&a, &b));
    let mut changed = shape.clone();
    changed.fill = false;
    changed.stroke = Some(Default::default());
    let c = cpu
        .vectors
        .get(&cpu.inputs, "vector", &changed, affine, 4)
        .unwrap();
    assert!(!Arc::ptr_eq(&a, &c));
    let mut layer = layer_json_reveal();
    layer["start_frame"] = json!(4);
    let scene = make_scene(layer);
    let frame = renderer(&scene, Backend::Cpu).render(&scene, 8).unwrap();
    assert_eq!(alpha(&frame, 15, 12), 255);
    assert_eq!(alpha(&frame, 16, 12), 0);
}
fn layer_json_reveal() -> Value {
    let mut shape = line();
    shape["fill"] = json!(false);
    shape["stroke"] = json!({"width":2});
    shape["reveal"] = json!({"keyframes":[{"frame":0,"range":{"start":0,"end":0}},{"frame":8,"range":{"start":0,"end":1}}]});
    make_layer(shape)
}
#[test]
fn vector_resolved_inputs_reject_missing_ids_topology_and_resolved_command_budget_before_render() {
    let mut shape = shape(json!({"type":"svg_path","asset":"svg","path_id":"missing"}));
    let mut scene = make_scene(make_layer(shape.clone()));
    scene.assets.push(rve_scene::Asset {
        id: "svg".into(),
        path: "asset.svg".into(),
        kind: rve_scene::AssetKind::Svg,
    });
    let mut inputs = RendererInputs::default();
    inputs.asset_bytes.insert("svg".into(),Arc::from(br#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><path id="box" d="M2 2H26V26H2Z"/></svg>"#.as_slice()));
    assert!(inputs.validate(&scene, &ResourceLimits::default()).is_err());
    assert!(Renderer::new_with_inputs(&scene, inputs.clone(), Backend::Cpu).is_err());
    shape["source"]["path_id"] = json!("box");
    shape["morph"] = json!({"target":inline(vec![json!({"type":"move","to":[1,1]}),json!({"type":"line","to":[2,2]})],"non_zero"),"keyframes":[{"frame":0,"progress":0}]});
    scene.layers[0].content =
        serde_json::from_value(json!({"type":"vector","shape":shape})).unwrap();
    assert!(inputs.validate(&scene, &ResourceLimits::default()).is_err());
    if let Content::Vector { shape } = &mut scene.layers[0].content {
        shape.morph = None;
    }
    let limits = ResourceLimits {
        max_total_vector_commands: 2,
        ..ResourceLimits::default()
    };
    assert!(inputs.validate(&scene, &limits).is_err());
    assert!(inputs.validate(&scene, &ResourceLimits::default()).is_ok());
    let frame = Renderer::new_with_inputs(&scene, inputs, Backend::Cpu)
        .unwrap()
        .render(&scene, 0)
        .unwrap();
    assert_eq!(alpha(&frame, 10, 10), 255);
}

#[cfg(feature = "gpu")]
#[test]
fn vector_actual_metal_holes_caps_reveal_morph_masks_effects_and_random_seeks_match_cpu() {
    let mut scenes = Vec::new();
    for (rule, reverse, hole) in [
        ("non_zero", false, false),
        ("non_zero", true, true),
        ("even_odd", false, true),
    ] {
        scenes.push((make_scene(make_layer(ring(rule, reverse))), Some(hole)));
    }
    for cap in ["butt", "round", "square"] {
        let mut shape = line();
        shape["fill"] = json!(false);
        shape["stroke"] = json!({"width":6,"line_cap":cap});
        scenes.push((make_scene(make_layer(shape)), None));
    }
    scenes.push((make_scene(make_layer(morph_shape())), None));
    scenes.push((make_scene(layer_json_reveal()), None));
    let mut layer = make_layer(morph_shape());
    layer["effects"] = json!([{"type":"glow","sigma":1,"color":[0.3,0.5,1,0.5],"intensity":0.5},{"type":"blur","sigma":0.7}]);
    layer["mask"] = json!({"content":{"type":"vector","shape":ring("even_odd",false)},"transform":{"opacity":0.75}});
    layer["transform"] = json!({"opacity":0.6});
    scenes.push((make_scene(layer), None));
    let mut max_difference = 0u8;
    for (scene, hole) in scenes {
        let mut cpu = renderer(&scene, Backend::Cpu);
        let mut gpu = renderer(&scene, Backend::Gpu);
        eprintln!("vector adapter: {}", gpu.gpu_adapter_info().unwrap());
        let expected = gpu.render(&scene, 4).unwrap();
        for frame in [0, 8, 4, 15, 2, 4] {
            let a = cpu.render(&scene, frame).unwrap();
            let b = gpu.render(&scene, frame).unwrap();
            if let Some(hole) = hole {
                assert_ring(&a, hole);
                assert_ring(&b, hole);
            }
            if frame == 4 {
                assert_eq!(b, expected);
            }
            let alpha_max = a
                .rgba
                .chunks_exact(4)
                .zip(b.rgba.chunks_exact(4))
                .map(|(a, b)| a[3].abs_diff(b[3]))
                .max()
                .unwrap();
            max_difference = max_difference.max(alpha_max);
            let mean = a
                .rgba
                .chunks_exact(4)
                .zip(b.rgba.chunks_exact(4))
                .map(|(a, b)| f64::from(a[3].abs_diff(b[3])))
                .sum::<f64>()
                / 1024.0;
            assert!(
                alpha_max <= 8 && mean < 0.25,
                "frame={frame} alpha_max={alpha_max} mean={mean}"
            );
        }
    }
    eprintln!("vector CPU/Metal worst alpha difference: {max_difference}");
}

fn curved() -> Value {
    shape(inline(
        vec![
            json!({"type":"move","to":[2,14]}),
            json!({"type":"cubic","control1":[10,2],"control2":[18,2],"to":[26,14]}),
            json!({"type":"line","to":[26,26]}),
            json!({"type":"line","to":[2,26]}),
            json!({"type":"close"}),
        ],
        "non_zero",
    ))
}
#[test]
fn vector_cubic_fill_and_self_intersection_have_independent_analytic_areas() {
    let scene = make_scene(make_layer(curved()));
    let frame = renderer(&scene, Backend::Cpu).render(&scene, 0).unwrap();
    // Cubic x=2+24t, y=5+(x-14)^2/16. Pixel[14,15]×[5,6] has area47/48.
    assert!(alpha(&frame, 14, 5).abs_diff(quantize(47.0 / 48.0)) <= 2);
    assert_eq!(alpha(&frame, 14, 4), 0);
    assert_eq!(alpha(&frame, 14, 6), 255);
    for rule in ["non_zero", "even_odd"] {
        let source = inline(
            vec![
                json!({"type":"move","to":[2,2]}),
                json!({"type":"line","to":[26,26]}),
                json!({"type":"line","to":[2,26]}),
                json!({"type":"line","to":[26,2]}),
                json!({"type":"close"}),
            ],
            rule,
        );
        let scene = make_scene(make_layer(shape(source)));
        let frame = renderer(&scene, Backend::Cpu).render(&scene, 0).unwrap();
        assert_eq!(alpha(&frame, 14, 14), 128);
        assert_eq!(alpha(&frame, 4, 14), 0);
        assert_eq!(alpha(&frame, 14, 6), 255);
    }
}
#[test]
fn vector_timeline_reverse_and_global_mask_clock_are_explicit() {
    let mut layer = layer_json_reveal();
    layer["timeline"] = json!({"stages":[{"mapping":{"start_frame":0,"delay_frames":0,"stagger_frames":0,"duration_frames":9,"iterations":null,"direction":"reverse"},"stagger_index":0}]});
    let scene = make_scene(layer);
    let mut cpu = renderer(&scene, Backend::Cpu);
    assert_eq!(alpha(&cpu.render(&scene, 0).unwrap(), 24, 12), 255);
    assert_eq!(alpha(&cpu.render(&scene, 8).unwrap(), 12, 12), 0);
    let half = cpu.render(&scene, 4).unwrap();
    assert_eq!(alpha(&half, 15, 12), 255);
    assert_eq!(alpha(&half, 16, 12), 0);
    let reveal = layer_json_reveal()["content"]["shape"].clone();
    let scene = make_scene(
        json!({"id":"masked","start_frame":4,"content":{"type":"rect","width":32,"height":32},"color":[1,1,1,1],"mask":{"content":{"type":"vector","shape":reveal}}}),
    );
    let frame = renderer(&scene, Backend::Cpu).render(&scene, 8).unwrap();
    assert_eq!(alpha(&frame, 24, 12), 255);
}
#[test]
fn vector_effective_geometry_cache_reuses_clamped_time_and_invalidates_affine() {
    let scene = make_scene(make_layer(morph_shape()));
    let mut renderer = renderer(&scene, Backend::Cpu);
    let Content::Vector { shape } = &scene.layers[0].content else {
        unreachable!()
    };
    let affine = Affine::new(&Transform::default()).unwrap();
    let a = renderer
        .vectors
        .get(&renderer.inputs, "shape", shape, affine, 8)
        .unwrap();
    let b = renderer
        .vectors
        .get(&renderer.inputs, "shape", shape, affine, 15)
        .unwrap();
    assert!(Arc::ptr_eq(&a, &b));
    let shifted = Affine::new(&Transform {
        x: 0.25,
        ..Transform::default()
    })
    .unwrap();
    let c = renderer
        .vectors
        .get(&renderer.inputs, "shape", shape, shifted, 15)
        .unwrap();
    assert!(!Arc::ptr_eq(&a, &c));
    let changed = Affine::new(&Transform {
        scale_x: 2.0,
        scale_y: 0.5,
        ..Transform::default()
    })
    .unwrap();
    let d = renderer
        .vectors
        .get(&renderer.inputs, "shape", shape, changed, 15)
        .unwrap();
    assert!(!Arc::ptr_eq(&c, &d));
}
#[test]
fn vector_cpu_area_work_limit_rejects_dense_geometry_before_quadratic_expansion() {
    let mut commands = vec![json!({"type":"move","to":[0,0]})];
    commands.extend((0..9000).map(|i| json!({"type":"line","to":[i%32, if i%2==0{2}else{30}]})));
    let scene = make_scene(make_layer(shape(inline(commands, "even_odd"))));
    assert!(scene.validate().is_ok());
    let error = renderer(&scene, Backend::Cpu)
        .render(&scene, 0)
        .unwrap_err();
    assert!(matches!(error, RenderError::ResourceLimit(_)));
}

#[cfg(feature = "gpu")]
#[test]
fn vector_actual_metal_curves_dash_joins_fractional_affines_and_opaque_mattes_match_cpu() {
    let mut layers = vec![make_layer(curved())];
    for join in ["miter", "bevel", "round"] {
        let mut shape = shape(inline(
            vec![
                json!({"type":"move","to":[6,12]}),
                json!({"type":"line","to":[18,12]}),
                json!({"type":"line","to":[18,24]}),
            ],
            "non_zero",
        ));
        shape["fill"] = json!(false);
        shape["stroke"] = json!({"width":8,"line_join":join,"line_cap":"round"});
        layers.push(make_layer(shape));
    }
    let mut dashed = line();
    dashed["fill"] = json!(false);
    dashed["stroke"] = json!({"width":2,"dash_array":[4,3,2],"dash_offset":-2,"line_cap":"round"});
    dashed["reveal"] = json!({"keyframes":[{"frame":0,"range":{"start":0,"end":0}},{"frame":8,"range":{"start":0.25,"end":0.9}}]});
    layers.push(make_layer(dashed));
    let mut transformed = make_layer(curved());
    transformed["transform"] =
        json!({"x":7.25,"y":0.333,"rotation_degrees":11,"scale_x":0.75,"scale_y":1.1});
    layers.push(transformed);
    let mut worst_alpha = 0;
    let mut worst_matte = 0;
    for layer in layers {
        let mut scene = make_scene(layer);
        scene.background = [0.05, 0.1, 0.2, 1.0];
        scene.layers[0].color = [0.2, 0.6, 1.0, 0.7];
        let mut cpu = renderer(&scene, Backend::Cpu);
        let mut gpu = renderer(&scene, Backend::Gpu);
        for frame in [0, 4, 8, 15, 4] {
            let a = cpu.render(&scene, frame).unwrap();
            let b = gpu.render(&scene, frame).unwrap();
            let max = a
                .rgba
                .iter()
                .zip(&b.rgba)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            worst_matte = worst_matte.max(max);
            let mean = a
                .rgba
                .iter()
                .zip(&b.rgba)
                .map(|(a, b)| f64::from(a.abs_diff(*b)))
                .sum::<f64>()
                / a.rgba.len() as f64;
            assert!(
                max <= 3 && mean < 0.05,
                "opaque frame={frame} max={max} mean={mean}"
            );
        }
        scene.background = [0.0; 4];
        scene.layers[0].color = [1.0; 4];
        for frame in [0, 4, 8] {
            let a = cpu.render(&scene, frame).unwrap();
            let b = gpu.render(&scene, frame).unwrap();
            let max = a
                .rgba
                .chunks_exact(4)
                .zip(b.rgba.chunks_exact(4))
                .map(|(a, b)| a[3].abs_diff(b[3]))
                .max()
                .unwrap();
            worst_alpha = worst_alpha.max(max);
            assert!(max <= 1, "transparent frame={frame} alpha_max={max}");
        }
    }
    eprintln!(
        "vector curves/joins/dashes/affines worst alpha={worst_alpha}, opaque RGB={worst_matte}"
    );
}

#[test]
fn vector_reused_renderer_rechecks_resolved_aggregate_and_named_morph_correspondence() {
    // Nine references exceed the aggregate command budget although each named path is individually valid.
    let mut data = String::from("M2 1");
    for i in 0..16_380 {
        data.push_str(if i % 2 == 0 { "L2 2" } else { "L2 1" });
    }
    let svg = format!(
        "<svg width=\"32\" height=\"32\"><path id=\"dense\" fill=\"none\" stroke=\"black\" d=\"{data}\"/><path id=\"box\" d=\"M2 2H26V26H2Z\"/><path id=\"line\" d=\"M2 2L26 26\"/></svg>"
    );
    let mut scene = make_scene(
        json!({"id":"first","content":{"type":"rect","width":2,"height":2},"color":[1,1,1,1]}),
    );
    scene.assets.push(rve_scene::Asset {
        id: "svg".into(),
        path: "geometry.svg".into(),
        kind: rve_scene::AssetKind::Svg,
    });
    for i in 1..9 {
        let mut layer = scene.layers[0].clone();
        layer.id = format!("layer-{i}");
        scene.layers.push(layer);
    }
    let mut inputs = RendererInputs::default();
    inputs
        .asset_bytes
        .insert("svg".into(), Arc::from(svg.into_bytes()));
    let mut reused = Renderer::new_with_inputs(&scene, inputs.clone(), Backend::Cpu).unwrap();
    let initial = reused.render(&scene, 0).unwrap();
    let dense:Content=serde_json::from_value(json!({"type":"vector","shape":{"source":{"type":"svg_path","asset":"svg","path_id":"dense"}}})).unwrap();
    for layer in &mut scene.layers {
        layer.content = dense.clone();
    }
    assert!(scene.validate().is_ok());
    assert!(Renderer::new_with_inputs(&scene, inputs, Backend::Cpu).is_err());
    assert!(matches!(
        reused.render(&scene, 0),
        Err(RenderError::ResourceLimit(
            "aggregate resolved vector commands"
        ))
    ));
    for layer in &mut scene.layers {
        layer.content = Content::Rect {
            width: 2.0,
            height: 2.0,
            radius: 0.0,
        };
    }
    assert_eq!(reused.render(&scene, 0).unwrap(), initial);
    scene.layers[0].content=serde_json::from_value(json!({"type":"vector","shape":{"source":{"type":"svg_path","asset":"svg","path_id":"box"},"morph":{"target":{"type":"svg_path","asset":"svg","path_id":"line"},"keyframes":[{"frame":0,"progress":0}]}}})).unwrap();
    assert!(scene.validate().is_ok());
    assert!(
        matches!(reused.render(&scene,0),Err(RenderError::Vector(message)) if message.contains("topology"))
    );
}
