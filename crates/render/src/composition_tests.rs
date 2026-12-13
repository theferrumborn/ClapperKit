//! Discriminating nested-surface tests use analytical pixels, not snapshots of the implementation.

use super::*;
use serde_json::{Value, json};

fn rect(id: &str, width: f64, height: f64) -> Value {
    json!({"id":id,"content":{"type":"rect","width":width,"height":height},"color":[1,1,1,1]})
}
fn instance(id: &str, composition: &str) -> Value {
    json!({"id":id,"content":{"type":"composition","composition":composition},"color":[1,1,1,1]})
}
fn definition(id: &str, layers: Vec<Value>) -> Value {
    json!({"id":id,"width":8,"height":8,"duration_frames":4,"background":[0,0,0,0],"layers":layers})
}
fn scene(layers: Vec<Value>, definitions: Vec<Value>) -> Scene {
    serde_json::from_value(
        json!({"schema_version":5,"name":"isolated composition numeric","width":24,"height":16,
        "fps":{"numerator":30000,"denominator":1001},"duration_frames":16,"seed":2026,
        "background":[0,0,0,0],"fonts":[],"compositions":definitions,"layers":layers}),
    )
    .unwrap()
}
fn renderer(scene: &Scene, backend: Backend) -> Renderer {
    Renderer::new_with_inputs(scene, RendererInputs::default(), backend).unwrap()
}
fn pixel(frame: &Frame, x: u32, y: u32) -> [u8; 4] {
    frame.rgba[((y * frame.width + x) * 4) as usize..][..4]
        .try_into()
        .unwrap()
}

#[test]
fn composition_isolates_overlap_then_applies_group_opacity_once() {
    let mut second = rect("second", 6.0, 8.0);
    second["transform"] = json!({"x":2});
    let mut group = instance("group", "union");
    group["transform"] = json!({"x":4,"y":3,"opacity":0.5});
    let scene = scene(
        vec![group],
        vec![definition("union", vec![rect("first", 6.0, 8.0), second])],
    );
    let frame = renderer(&scene, Backend::Cpu).render(&scene, 0).unwrap();
    // Both disjoint interiors and the overlap have alpha 0.5; flattening would yield 0.75.
    for x in [4, 7, 10, 11] {
        assert_eq!(pixel(&frame, x, 5), [255, 255, 255, 128]);
    }
    assert_eq!(pixel(&frame, 12, 5), [0; 4]);
    let graph = graph::RenderGraph::for_frame(&scene, 0).unwrap();
    graph.validate().unwrap();
    assert_eq!(
        graph
            .passes
            .iter()
            .filter(|pass| pass.kind == graph::PassKind::ColorEncode)
            .count(),
        1
    );
    assert_eq!(
        graph
            .passes
            .iter()
            .filter(|pass| pass.kind == graph::PassKind::Readback)
            .count(),
        1
    );
    assert!(
        graph
            .passes
            .iter()
            .any(|pass| pass.reads.contains(&graph::Resource::Target(
                1,
                graph::TargetResource::Accumulator
            )))
    );
}

#[test]
fn graph_rejects_float_source_aliases_and_child_encoding() {
    let scene = scene(
        vec![instance("group", "child")],
        vec![definition("child", vec![])],
    );
    let mut graph = graph::RenderGraph::for_frame(&scene, 0).unwrap();
    let index = graph
        .passes
        .iter()
        .position(|pass| pass.kind == graph::PassKind::Paint)
        .unwrap();
    graph.passes[index].writes = graph.passes[index].reads.clone();
    assert!(graph.validate().unwrap_err().contains("aliases"));
    let mut graph = graph::RenderGraph::for_frame(&scene, 0).unwrap();
    graph
        .passes
        .iter_mut()
        .find(|pass| pass.kind == graph::PassKind::ColorEncode)
        .unwrap()
        .target_id = 1;
    assert!(graph.validate().unwrap_err().contains("child target"));
}

#[test]
fn nested_float_surfaces_keep_sub_byte_alpha_until_final_encode() {
    let mut leaf = definition("leaf", vec![]);
    leaf["background"] = json!([1, 0, 0, 0.001]);
    let middle = definition("middle", vec![instance("same", "leaf")]);
    let mut scene = scene(vec![instance("same", "middle")], vec![leaf, middle]);
    scene.background = [0.0, 0.0, 0.0, 1.0];
    let frame = renderer(&scene, Backend::Cpu).render(&scene, 0).unwrap();
    assert_eq!(pixel(&frame, 3, 3), [3, 0, 0, 255]);
    assert_eq!(pixel(&frame, 8, 3), [0, 0, 0, 255]);
}

#[test]
fn child_native_clip_background_and_both_mask_coordinate_spaces_are_independent() {
    let mut content = rect("local", 16.0, 16.0);
    content["mask"] = json!({"content":{"type":"rect","width":4,"height":8},"transform":{"x":2}});
    let mut child = definition("clipped", vec![content]);
    child["background"] = json!([0, 0, 1, 0.25]);
    let mut group = instance("placed", "clipped");
    group["transform"] = json!({"x":4,"y":2,"opacity":0.5});
    group["mask"] =
        json!({"content":{"type":"rect","width":4,"height":8},"transform":{"x":7,"y":2}});
    let scene = scene(vec![group], vec![child]);
    let frame = renderer(&scene, Backend::Cpu).render(&scene, 0).unwrap();
    assert_eq!(pixel(&frame, 6, 4), [0; 4]);
    assert_eq!(pixel(&frame, 7, 4), [255, 255, 255, 128]);
    assert_eq!(pixel(&frame, 9, 4), [255, 255, 255, 128]);
    assert_eq!(pixel(&frame, 10, 4), [0, 0, 255, 32]);
    assert_eq!(pixel(&frame, 11, 4), [0; 4]);
    assert_eq!(pixel(&frame, 12, 4), [0; 4]);
}

#[test]
fn composition_start_reverse_delay_end_and_shuffled_seeks_use_child_clock() {
    let mut child = definition("short", vec![]);
    child["background"] = json!([0, 1, 0, 1]);
    let mut group = instance("clock", "short");
    group["start_frame"] = json!(3);
    let mut scene = scene(vec![group], vec![child]);
    let mut renderer = renderer(&scene, Backend::Cpu);
    for frame in [7, 3, 6, 2, 4, 15, 0, 3] {
        let value = renderer.render(&scene, frame).unwrap();
        assert_eq!(
            pixel(&value, 2, 2)[3],
            if (3..7).contains(&frame) { 255 } else { 0 }
        );
    }
    scene.layers[0].timeline = Some(serde_json::from_value(json!({"stages":[{"mapping":{
        "start_frame":3,"delay_frames":2,"stagger_frames":0,"duration_frames":4,"iterations":1,"direction":"reverse"},"stagger_index":0}]})).unwrap());
    for frame in [9, 5, 8, 4, 6, 15, 0, 5] {
        let value = renderer.render(&scene, frame).unwrap();
        assert_eq!(
            pixel(&value, 2, 2)[3],
            if (5..9).contains(&frame) { 255 } else { 0 }
        );
    }
}

#[test]
fn unused_definition_vector_inputs_are_resolved_and_reused_renderer_readmits_them() {
    let shape = json!({"type":"vector","shape":{"source":{"type":"svg_path","asset":"global","path_id":"valid"}}});
    let mut layer = rect("local", 1.0, 1.0);
    layer["content"] = shape;
    let mut scene = scene(vec![], vec![definition("unused", vec![layer])]);
    scene.assets = vec![rve_scene::Asset {
        id: "global".into(),
        path: "global.svg".into(),
        kind: rve_scene::AssetKind::Svg,
    }];
    let mut inputs = RendererInputs::default();
    inputs.asset_bytes.insert("global".into(), Arc::from(br#"<svg xmlns="http://www.w3.org/2000/svg"><path id="valid" d="M0 0 L4 0 L4 4 Z"/></svg>"#.as_slice()));
    let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Cpu).unwrap();
    renderer.render(&scene, 0).unwrap();
    let Content::Vector { shape } = &mut scene.compositions[0].layers[0].content else {
        unreachable!()
    };
    shape.source = rve_scene::VectorSource::SvgPath {
        asset: "global".into(),
        path_id: "missing".into(),
    };
    assert!(matches!(
        renderer.render(&scene, 0),
        Err(RenderError::Vector(_))
    ));
}

#[test]
fn reused_renderer_readmits_resolved_svg_work_when_only_dag_topology_changes() {
    let layer = json!({"id":"vector","content":{"type":"vector","shape":{"source":{
        "type":"svg_path","asset":"global","path_id":"dense"}}},"color":[1,1,1,1]});
    let mut scene = scene(vec![], vec![definition("child", vec![layer])]);
    scene.assets = vec![rve_scene::Asset {
        id: "global".into(),
        path: "global.svg".into(),
        kind: rve_scene::AssetKind::Svg,
    }];
    // 1,026 resolved commands fit the declared budget; 130 references exceed its expanded budget.
    let mut path = String::from("M 0 0 ");
    for index in 0..1024 {
        path.push_str(&format!("L {} {} ", index % 8, index / 8 % 8));
    }
    path.push('Z');
    let svg =
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg"><path id="dense" d="{path}"/></svg>"#);
    let mut inputs = RendererInputs::default();
    inputs
        .asset_bytes
        .insert("global".into(), Arc::from(svg.into_bytes()));
    let mut renderer = Renderer::new_with_inputs(&scene, inputs.clone(), Backend::Cpu).unwrap();
    renderer.render(&scene, 0).unwrap();
    for index in 0..130 {
        scene
            .layers
            .push(serde_json::from_value(instance(&format!("instance{index}"), "child")).unwrap());
    }
    scene.validate().unwrap();
    assert!(matches!(
        Renderer::new_with_inputs(&scene, inputs, Backend::Cpu),
        Err(RenderError::ResourceLimit(
            "expanded resolved vector commands"
        ))
    ));
    assert!(matches!(
        renderer.render(&scene, 0),
        Err(RenderError::ResourceLimit(
            "expanded resolved vector commands"
        ))
    ));
}

#[test]
fn repeated_nested_vectors_share_frame_work_and_warm_cache_still_spends_the_budget() {
    let vector = json!({"id":"local","content":{"type":"vector","shape":{"source":{"type":"inline","path":{
        "commands":[{"type":"move","to":[1,1]},{"type":"line","to":[7,1]},
        {"type":"line","to":[7,7]},{"type":"line","to":[1,7]},{"type":"close"}]}}}},"color":[1,1,1,1]});
    let mut scene = scene(
        vec![instance("first", "child"), instance("second", "child")],
        vec![definition("child", vec![vector])],
    );
    let mut renderer = renderer(&scene, Backend::Cpu);
    renderer.render(&scene, 0).unwrap();
    let both = renderer.frame_work.vector_raster;
    renderer.render(&scene, 0).unwrap();
    assert_eq!(renderer.frame_work.vector_raster, both);
    scene.layers.pop();
    renderer.render(&scene, 0).unwrap();
    assert_eq!(renderer.frame_work.vector_raster * 2, both);
    let Content::Vector { shape } = &scene.compositions[0].layers[0].content else {
        unreachable!()
    };
    let prepared = renderer
        .vectors
        .get(
            &renderer.inputs,
            "probe",
            shape,
            Affine::new(&Transform::default()).unwrap(),
            0,
        )
        .unwrap();
    let mut work = 67_108_863;
    let mut mask = tiny_skia::Mask::new(8, 8).unwrap();
    assert!(matches!(
        crate::vector::raster(&prepared, &mut mask, &mut [0.0; 64], &mut work),
        Err(RenderError::ResourceLimit(_))
    ));
}

#[test]
fn expired_cpu_composition_skips_invalid_png_mask_before_decode() {
    let mut group = instance("group", "child");
    group["mask"] = json!({"content":{"type":"image","asset":"bad","width":8,"height":8}});
    let mut child = definition("child", vec![]);
    child["duration_frames"] = json!(1);
    let mut scene = scene(vec![group], vec![child]);
    scene.assets = vec![rve_scene::Asset {
        id: "bad".into(),
        path: "bad.png".into(),
        kind: rve_scene::AssetKind::Png,
    }];
    let mut inputs = RendererInputs::default();
    inputs
        .asset_bytes
        .insert("bad".into(), Arc::from(b"invalid PNG".as_slice()));
    let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Cpu).unwrap();
    assert!(renderer.render(&scene, 0).is_err());
    assert!(
        renderer
            .render(&scene, 1)
            .unwrap()
            .rgba
            .iter()
            .all(|byte| *byte == 0)
    );
}

#[test]
fn repeated_definitions_keep_scoped_particle_caches_and_deterministic_definition_seeds() {
    let particles = json!({"id":"same","content":{"type":"particles","radius":0.8,"emitter":{
        "seed":9,"start_frame":0,"interval_frames":1,"burst_count":2,"lifetime_frames":4,
        "emissions":null,"origin":[4,4],"position_spread":[2,2],"velocity_min":[0,0],
        "velocity_max":[0.2,0.2],"acceleration":[0,0]}},"color":[1,0.5,0,1]});
    let mut first = definition("first", vec![particles.clone()]);
    first["seed"] = json!(17);
    let mut second = definition("second", vec![particles]);
    second["seed"] = json!(31);
    let mut repeated = instance("repeated", "first");
    repeated["transform"] = json!({"x":8});
    let mut distinct = instance("distinct", "second");
    distinct["transform"] = json!({"x":16});
    let scene = scene(
        vec![instance("original", "first"), repeated, distinct],
        vec![first, second],
    );
    let mut renderer = renderer(&scene, Backend::Cpu);
    let expected = renderer.render(&scene, 2).unwrap();
    for frame in [0, 3, 1, 2] {
        let _ = renderer.render(&scene, frame).unwrap();
    }
    assert_eq!(renderer.render(&scene, 2).unwrap(), expected);
    let expected_ref = &expected;
    let region = |offset: u32| {
        (0..8)
            .flat_map(|y| (0..8).map(move |x| pixel(expected_ref, x + offset, y)))
            .collect::<Vec<_>>()
    };
    assert_eq!(region(0), region(8));
    assert_ne!(region(0), region(16));
}

#[test]
fn nested_targets_and_shared_caches_fail_preflight_before_large_allocations() {
    let mut leaf = definition("leaf", vec![]);
    // Cross the same total-memory bound after omitting the unused asset pool.
    leaf["width"] = json!(2112);
    leaf["height"] = json!(2112);
    let mut middle = definition("middle", vec![instance("local", "leaf")]);
    middle["width"] = json!(2112);
    middle["height"] = json!(2112);
    let mut scene = scene(vec![instance("root", "middle")], vec![leaf, middle]);
    scene.width = 2112;
    scene.height = 2112;
    scene.validate().unwrap();
    let mut renderer = renderer(&scene, Backend::Cpu);
    assert!(matches!(
        renderer.render(&scene, 0),
        Err(RenderError::ResourceLimit(_))
    ));
    assert!(renderer.cpu.as_ref().unwrap().allocated_pixels() == 0);
}

#[cfg(feature = "gpu")]
#[test]
fn nested_compositions_metal_match_cpu_and_use_one_final_readback() {
    let mut child_layer = rect("same", 7.5, 6.25);
    child_layer["transform"] = json!({"x":0.25,"y":0.5});
    child_layer["mask"] =
        json!({"content":{"type":"circle","radius":3.5},"transform":{"x":4,"y":4}});
    let leaf = definition("leaf", vec![child_layer]);
    let mut middle_layer = instance("same", "leaf");
    middle_layer["transform"] = json!({"x":0.2,"y":0.1,"opacity":0.4});
    let middle = definition("middle", vec![middle_layer]);
    let mut left = instance("left", "middle");
    left["transform"] = json!({"x":1.25,"y":2.5,"opacity":0.6});
    let mut right = instance("right", "middle");
    right["transform"] = json!({"x":11.5,"y":3.25,"rotation_degrees":6});
    let scene = scene(vec![left, right], vec![leaf, middle]);
    let cpu = renderer(&scene, Backend::Cpu).render(&scene, 0).unwrap();
    let mut gpu = renderer(&scene, Backend::Gpu);
    let before = gpu.gpu.as_ref().unwrap().readback_count();
    let actual = gpu.render(&scene, 0).unwrap();
    assert_eq!(gpu.gpu.as_ref().unwrap().readback_count() - before, 1);
    let max = cpu
        .rgba
        .iter()
        .zip(&actual.rgba)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap();
    assert!(max <= 3, "maximum nested Metal error {max}");
}
