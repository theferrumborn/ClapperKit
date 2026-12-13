//! Camera acceptance uses analytical interiors and independent projection ratios.

use super::*;
use serde_json::{Value, json};

fn camera() -> Value {
    json!({"position":[32,24,-1000],"projection":{"type":"perspective","focal_length_px":1000},"near":1,"far":4000})
}

fn rect(id: &str, x: f64, y: f64, z: f64, color: [f32; 4]) -> Value {
    json!({"id":id,"content":{"type":"rect","width":8,"height":8},"color":color,
        "transform":{"x":x,"y":y},"depth":{"z":z}})
}

fn scene(layers: Vec<Value>) -> Scene {
    serde_json::from_value(
        json!({"schema_version":6,"name":"camera numerical acceptance","width":64,"height":48,
        "fps":{"numerator":30,"denominator":1},"duration_frames":20,"background":[0,0,0,0],
        "fonts":[],"camera":camera(),"layers":layers}),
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

fn rendered(scene: &Scene) -> Frame {
    renderer(scene, Backend::Cpu).render(scene, 0).unwrap()
}

#[test]
fn projection_subtracts_large_origin_before_scale_and_roll_rotates_about_center() {
    let mut value = scene(vec![rect("plane", 10_000_000., 10_000_000., 0., [1.; 4])]);
    let camera = value.camera.as_mut().unwrap();
    camera.position = [10_000_000., 10_000_000., -1e-15];
    camera.near = 1e-16;
    let tree = value.evaluate_tree(0).unwrap();
    let placed = renderer(&value, Backend::Cpu)
        .layer_placement(&tree.layers[0], 0, "test")
        .unwrap();
    // Precomputing a huge camera translation would lose this exact principal point.
    assert_eq!([placed.transform.x, placed.transform.y], [32., 24.]);
    value.camera.as_mut().unwrap().position = [32., 24., -1000.];
    value.camera.as_mut().unwrap().roll_degrees = 90.;
    value.layers[0].transform.x = 40.;
    value.layers[0].transform.y = 24.;
    let tree = value.evaluate_tree(0).unwrap();
    let placed = renderer(&value, Backend::Cpu)
        .layer_placement(&tree.layers[0], 0, "test")
        .unwrap();
    assert!((placed.transform.x - 32.).abs() < 1e-12);
    assert!((placed.transform.y - 16.).abs() < 1e-12);
    assert_eq!(placed.transform.rotation_degrees, -90.);
}

#[test]
fn identity_preserves_legacy_bytes_and_projection_pan_is_depth_dependent() {
    let original = scene(vec![rect("plane", 32., 24., 0., [1.; 4])]);
    let mut legacy = original.clone();
    legacy.schema_version = 5;
    legacy.camera = None;
    legacy.layers[0].depth = None;
    assert_eq!(rendered(&original), rendered(&legacy));
    for (z, expected_x) in [(-500., 28), (0., 30), (1000., 31)] {
        let mut value = scene(vec![rect("plane", 32., 24., z, [1.; 4])]);
        value.camera.as_mut().unwrap().position[0] += 2.;
        let image = rendered(&value);
        assert_eq!(pixel(&image, expected_x, 25), [255; 4]);
        assert_eq!(pixel(&image, expected_x - 1, 25), [0; 4]);
    }
}

#[test]
fn dolly_changes_relative_plane_scales_while_zoom_is_uniform() {
    let baseline = scene(vec![rect("plane", 32., 24., 0., [1.; 4])]);
    for (z, ratio) in [(-500., 2.), (0., 4. / 3.), (1000., 8. / 7.)] {
        let mut value = baseline.clone();
        value.layers[0].depth.as_mut().unwrap().z = z;
        let before = value.evaluate_tree(0).unwrap().layers[0]
            .projection
            .unwrap()
            .scale;
        value.camera.as_mut().unwrap().position[2] = -750.;
        let after = value.evaluate_tree(0).unwrap().layers[0]
            .projection
            .unwrap()
            .scale;
        assert!((after / before - ratio).abs() < 1e-12);
        value.camera.as_mut().unwrap().position[2] = -1000.;
        value.camera.as_mut().unwrap().zoom = 2.;
        assert!(
            (value.evaluate_tree(0).unwrap().layers[0]
                .projection
                .unwrap()
                .scale
                / before
                - 2.)
                .abs()
                < 1e-12
        );
    }
}

#[test]
fn finite_effective_scale_with_subnormal_distance_renders() {
    let mut value = scene(vec![rect("plane", 32., 24., 0., [1.; 4])]);
    let camera = value.camera.as_mut().unwrap();
    camera.position[2] = -1e-310;
    camera.near = 1e-311;
    camera.far = 1.;
    camera.zoom = 1e-310;
    let image = rendered(&value);
    assert_eq!(pixel(&image, 31, 25), [0; 4]);
    assert_eq!(pixel(&image, 33, 25), [255; 4]);
}

#[test]
fn singular_sources_skip_invalid_png_children_masks_and_effects_on_cpu_and_metal() {
    #[cfg(feature = "gpu")]
    let backends = [Backend::Cpu, Backend::Gpu];
    #[cfg(not(feature = "gpu"))]
    let backends = [Backend::Cpu];
    for with_camera in [false, true] {
        for kind in ["image", "child", "mask", "mask_geometry"] {
            let mut value = serde_json::to_value(scene(vec![])).unwrap();
            let image = json!({"type":"image","asset":"bad","width":8,"height":8});
            let mut layer = json!({"id":"empty","content":image,"color":[1,1,1,1],
                "transform":{"x":32,"y":24,"scale_x":0},"effects":[{"type":"blur","sigma":1}]});
            if kind == "child" {
                layer["content"] = json!({"type":"composition","composition":"child"});
                value["compositions"] = json!([{"id":"child","width":8,"height":8,"duration_frames":20,
                    "background":[0,0,0,0],"layers":[{"id":"badchild","content":image,"color":[1,1,1,1]}]}]);
            } else if kind.starts_with("mask") {
                layer["content"] = json!({"type":"rect","width":8,"height":8});
                layer["mask"] = json!({"content":image,"transform":{"x":32,"y":24}});
                if kind == "mask_geometry" {
                    layer["mask"]["transform"]["scale_x"] = json!(1e-200);
                }
            }
            value["layers"] = json!([layer]);
            if !with_camera {
                value.as_object_mut().unwrap().remove("camera");
            }
            value["assets"] = json!([{"id":"bad","path":"bad.png","kind":"png"}]);
            let mut value: Scene = serde_json::from_value(value).unwrap();
            let mut inputs = RendererInputs::default();
            inputs
                .asset_bytes
                .insert("bad".into(), Arc::from(b"invalid PNG".as_slice()));
            for backend in backends {
                let mut engine =
                    Renderer::new_with_inputs(&value, inputs.clone(), backend).unwrap();
                let result = engine.render(&value, 0);
                // Decoding these captured bytes always errors; successful transparency proves omission.
                assert!(
                    result
                        .as_ref()
                        .is_ok_and(|image| image.rgba.iter().all(|byte| *byte == 0)),
                    "{backend:?} camera={with_camera} source={kind}: {result:?}"
                );
                if let Some(cpu) = &engine.cpu {
                    assert_eq!(cpu.allocated_filter_pixels(), 0);
                }
                #[cfg(feature = "gpu")]
                if let Some(gpu) = &engine.gpu {
                    assert_eq!(gpu.child_target_allocations(), 0);
                    assert_eq!(gpu.readback_count(), 1);
                }
                value.layers[0].transform.scale_x = 1.;
                let positive = engine.render(&value, 0);
                if kind == "mask_geometry" {
                    assert!(positive.is_err());
                } else {
                    assert!(
                        matches!(positive, Err(RenderError::Asset(_))),
                        "{positive:?}"
                    );
                }
                value.layers[0].transform.scale_x = 0.;
            }
        }
    }
}

#[test]
fn depth_order_is_far_to_near_with_stable_ties_and_linear_alpha() {
    let mut value = scene(vec![
        rect("near", 32., 24., 0., [1., 0., 0., 0.5]),
        rect("far", 32., 24., 1000., [0., 0., 1., 0.5]),
    ]);
    // Both planes cover this interior; painter order first leaves blue dominant.
    assert_eq!(pixel(&rendered(&value), 33, 25), [156, 0, 213, 191]);
    value.camera.as_mut().unwrap().order = rve_scene::CameraOrder::Depth;
    assert_eq!(pixel(&rendered(&value), 33, 25), [213, 0, 156, 191]);
    value.layers[1].depth.as_mut().unwrap().z = 0.;
    assert_eq!(pixel(&rendered(&value), 33, 25), [156, 0, 213, 191]);
}

#[test]
fn projected_mask_uses_owner_coordinates_and_gradient_uses_source_coordinates() {
    let mut layer = rect("source", 28., 20., -500., [1.; 4]);
    layer["mask"] =
        json!({"content":{"type":"rect","width":4,"height":8},"transform":{"x":30,"y":20}});
    layer["gradient"] = json!({"type":"linear","start":[0,0],"end":[8,0],"stops":[
        {"offset":0,"color":[0,0,0,1]},{"offset":1,"color":[1,1,1,1]}]});
    let value = scene(vec![layer]);
    let image = rendered(&value);
    assert_eq!(pixel(&image, 27, 20), [0; 4]);
    // P(x)=32+2*(x-32): owner mask x30..34 becomes output x28..36.
    assert_eq!(pixel(&image, 36, 20), [0; 4]);
    assert!(pixel(&image, 28, 20)[0] > 120);
    assert!(pixel(&image, 35, 20)[0] > pixel(&image, 28, 20)[0]);
    assert_eq!(pixel(&image, 28, 20)[3], 255);
}

#[test]
fn blur_and_glow_sigma_remain_in_owner_output_pixels() {
    let mut layer = rect("source", 32., 24., 0., [1., 0.5, 0., 1.]);
    layer["effects"] = json!([{"type":"blur","sigma":1.5},
        {"type":"glow","sigma":2.5,"color":[0,0,1,1],"intensity":0.6}]);
    let value = scene(vec![layer]);
    let mut twice_projected = value.clone();
    twice_projected.layers[0].depth.as_mut().unwrap().z = -500.;
    twice_projected.layers[0].transform.scale_x = 0.5;
    twice_projected.layers[0].transform.scale_y = 0.5;
    // Identical effective source placement must produce identical output-space filter radii.
    assert_eq!(rendered(&value), rendered(&twice_projected));
}

fn nested_scene() -> Scene {
    let mut value = serde_json::to_value(scene(vec![])).unwrap();
    let mut child_camera = camera();
    child_camera["position"] = json!([8, 8, -1000]);
    child_camera["zoom"] = json!(2);
    value["compositions"] = json!([{"id":"child","width":16,"height":16,"duration_frames":20,
        "background":[0,0,0,0],"camera":child_camera,"layers":[rect("local",8.,8.,0.,[1.,0.,0.,1.])]}]);
    value["layers"] = json!([{"id":"group","content":{"type":"composition","composition":"child"},
        "color":[1,1,1,1],"transform":{"x":32,"y":24},"depth":{"z":1000}}]);
    serde_json::from_value(value).unwrap()
}

#[test]
fn child_camera_is_native_then_parent_projects_flattened_group_once() {
    let value = nested_scene();
    let image = rendered(&value);
    // Child red starts at native x8; parent half-scale group starts at x32.
    assert_eq!(pixel(&image, 35, 29), [0; 4]);
    assert_eq!(pixel(&image, 36, 29), [255, 0, 0, 255]);
    assert_eq!(pixel(&image, 39, 29), [255, 0, 0, 255]);
    assert_eq!(pixel(&image, 40, 29), [0; 4]);
}

fn clipped_invalid_mask() -> (Scene, RendererInputs) {
    let mut value = serde_json::to_value(nested_scene()).unwrap();
    value["layers"][0]["depth"] = json!({"z":-1001});
    value["layers"][0]["mask"] =
        json!({"content":{"type":"image","asset":"invalid","width":16,"height":16}});
    value["assets"] = json!([{"id":"invalid","path":"invalid.png","kind":"png"}]);
    let mut inputs = RendererInputs::default();
    inputs
        .asset_bytes
        .insert("invalid".into(), Arc::from(b"not a PNG".as_slice()));
    (serde_json::from_value(value).unwrap(), inputs)
}

#[test]
fn near_clipped_child_has_no_target_effect_mask_or_asset_decode() {
    let (value, inputs) = clipped_invalid_mask();
    let graph = graph::RenderGraph::for_frame(&value, 0).unwrap();
    assert_eq!(graph.targets.len(), 1);
    assert!(graph.passes.iter().all(|pass| pass.layer_id.is_none()));
    let mut renderer = Renderer::new_with_inputs(&value, inputs, Backend::Cpu).unwrap();
    assert!(
        renderer
            .render(&value, 0)
            .unwrap()
            .rgba
            .iter()
            .all(|byte| *byte == 0)
    );
}

#[test]
fn unrepresentable_projected_inverse_reports_frame_and_path() {
    let mut value = scene(vec![rect("tiny", 32., 24., 0., [1.; 4])]);
    value.camera.as_mut().unwrap().zoom = 1e-30;
    value.layers[0].transform.scale_x = 1e-10;
    let mut engine = renderer(&value, Backend::Cpu);
    assert!(matches!(
        engine.render(&value, 7),
        Err(RenderError::CameraGeometry { frame: 7, .. })
    ));
    value.camera.as_mut().unwrap().zoom = 1e-200;
    value.layers[0].transform.scale_x = 1.;
    assert!(matches!(
        engine.render(&value, 7),
        Err(RenderError::CameraGeometry { frame: 7, .. })
    ));
    // Exact zero scale retains the established transparent-source contract.
    value.layers[0].transform.scale_x = 0.;
    assert!(
        engine
            .render(&value, 7)
            .unwrap()
            .rgba
            .iter()
            .all(|byte| *byte == 0)
    );
}

#[cfg(feature = "gpu")]
#[test]
fn camera_metal_vector_image_float_child_parity_and_clipped_decode_gate() {
    let mut value = serde_json::to_value(nested_scene()).unwrap();
    value["layers"].as_array_mut().unwrap().push(json!({"id":"vector","content":{"type":"vector","shape":{
        "source":{"type":"inline","path":{"commands":[{"type":"move","to":[0,0]},
        {"type":"line","to":[6,0]},{"type":"line","to":[6,6]},{"type":"line","to":[0,6]},{"type":"close"}]}}}},
        "color":[0,1,0,1],"transform":{"x":20,"y":20},"depth":{"z":-500}}));
    value["layers"].as_array_mut().unwrap().push(
        json!({"id":"image","content":{"type":"image","asset":"png","width":6,"height":6},
        "color":[1,1,1,1],"transform":{"x":44,"y":22},"depth":{"z":0},"mask":{
        "content":{"type":"rect","width":4,"height":6},"transform":{"x":45,"y":22}}}),
    );
    value["assets"] = json!([{"id":"png","path":"sample.png","kind":"png"}]);
    let scene: Scene = serde_json::from_value(value).unwrap();
    let mut png_bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png_bytes, 2, 2);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&[0, 0, 255, 255].repeat(4))
            .unwrap();
    }
    let mut inputs = RendererInputs::default();
    inputs
        .asset_bytes
        .insert("png".into(), Arc::from(png_bytes));
    let cpu = Renderer::new_with_inputs(&scene, inputs.clone(), Backend::Cpu)
        .unwrap()
        .render(&scene, 0)
        .unwrap();
    let mut gpu = Renderer::new_with_inputs(&scene, inputs, Backend::Gpu).unwrap();
    eprintln!(
        "camera Metal adapter: {}",
        gpu.gpu.as_ref().unwrap().adapter_info
    );
    let before = gpu.gpu.as_ref().unwrap().readback_count();
    let start = std::time::Instant::now();
    let actual = gpu.render(&scene, 0).unwrap();
    eprintln!("camera Metal frame: {:?}", start.elapsed());
    assert_eq!(gpu.gpu.as_ref().unwrap().readback_count() - before, 1);
    // Straight RGB is unstable at transparent edges; compare premultiplied channels and alpha.
    let mut maximum = 0f32;
    for (a, b) in cpu.rgba.chunks_exact(4).zip(actual.rgba.chunks_exact(4)) {
        maximum = maximum.max(f32::from(a[3].abs_diff(b[3])));
        for c in 0..3 {
            maximum = maximum.max(
                (f32::from(a[c]) * f32::from(a[3]) / 255.
                    - f32::from(b[c]) * f32::from(b[3]) / 255.)
                    .abs(),
            );
        }
    }
    assert!(maximum <= 3., "alpha-aware camera Metal maximum {maximum}");
    for (x, y, expected) in [
        (10, 18, [0, 255, 0, 255]),
        (37, 29, [255, 0, 0, 255]),
        (46, 24, [0, 0, 255, 255]),
    ] {
        assert_eq!(pixel(&actual, x, y), expected);
    }
    let (clipped, inputs) = clipped_invalid_mask();
    let mut gpu = Renderer::new_with_inputs(&clipped, inputs, Backend::Gpu).unwrap();
    assert!(
        gpu.render(&clipped, 0)
            .unwrap()
            .rgba
            .iter()
            .all(|byte| *byte == 0)
    );
}

#[cfg(feature = "gpu")]
#[test]
fn camera_metal_roll_depth_crossing_effects_and_random_seeks_match_cpu() {
    let mut near = rect("moving", 28., 20., -400., [1., 0.1, 0., 0.7]);
    near["depth"] = json!({"keyframes":[{"frame":0,"value":-400}, {"frame":10,"value":400}]});
    near["effects"] = json!([{"type":"blur","sigma":1.25},
        {"type":"glow","sigma":2,"color":[1,0,0,1],"intensity":0.4}]);
    let mut value = serde_json::to_value(scene(vec![
        near,
        rect("fixed", 28., 20., 0., [0., 0.2, 1., 0.7]),
    ]))
    .unwrap();
    value["camera"]["order"] = json!("depth");
    value["camera"]["animations"] = json!([
        {"property":"roll_degrees","keyframes":[{"frame":0,"value":0},{"frame":10,"value":20}]},
        {"property":"x","keyframes":[{"frame":0,"value":31},{"frame":10,"value":33}]}]);
    let value: Scene = serde_json::from_value(value).unwrap();
    let mut cpu = renderer(&value, Backend::Cpu);
    let mut gpu = renderer(&value, Backend::Gpu);
    let mut first = None;
    for frame in [0, 10, 5, 15, 0] {
        let expected = cpu.render(&value, frame).unwrap();
        let before = gpu.gpu.as_ref().unwrap().readback_count();
        let actual = gpu.render(&value, frame).unwrap();
        assert_eq!(gpu.gpu.as_ref().unwrap().readback_count() - before, 1);
        let mut maximum = 0f32;
        for (a, b) in expected
            .rgba
            .chunks_exact(4)
            .zip(actual.rgba.chunks_exact(4))
        {
            maximum = maximum.max(f32::from(a[3].abs_diff(b[3])));
            for c in 0..3 {
                maximum = maximum.max(
                    (f32::from(a[c]) * f32::from(a[3]) / 255.
                        - f32::from(b[c]) * f32::from(b[3]) / 255.)
                        .abs(),
                );
            }
        }
        assert!(
            maximum <= 3.,
            "camera roll/effect frame {frame} maximum {maximum}"
        );
        if frame == 0 {
            if let Some(first) = &first {
                assert_eq!(first, &actual);
            } else {
                first = Some(actual);
            }
        }
    }
}

#[test]
fn scene34_anchor_keeps_pivot_fixed_and_projects_it_with_camera() {
    let mut layer = rect("pivot", 20., 16., 0., [1.; 4]);
    layer["content"] = json!({"type":"rect","width":12,"height":4});
    let mut value = scene(vec![layer]);
    value.schema_version = 34;
    value.layers[0].transform.anchor = Some([6., 2.]);
    value.layers[0].transform.rotation_degrees = 90.;
    value.camera = None;
    value.layers[0].depth = None;
    let tree = value.evaluate_tree(0).unwrap();
    let placed = renderer(&value, Backend::Cpu)
        .layer_placement(&tree.layers[0], 0, "pivot")
        .unwrap();
    let pivot = placed.affine.point(6., 2.);
    assert!((pivot.0 - 26.).abs() < 1e-10 && (pivot.1 - 18.).abs() < 1e-10);
    let image = rendered(&value);
    // A 12×4 rectangle turns into a 4×12 rectangle around its own center.
    assert_eq!(pixel(&image, 25, 13), [255; 4]);
    assert_eq!(pixel(&image, 21, 17), [0; 4]);

    value.camera = Some(serde_json::from_value(camera()).unwrap());
    let camera = value.camera.as_mut().unwrap();
    camera.zoom = 2.;
    camera.roll_degrees = 90.;
    let tree = value.evaluate_tree(0).unwrap();
    let placed = renderer(&value, Backend::Cpu)
        .layer_placement(&tree.layers[0], 0, "pivot")
        .unwrap();
    let projected = placed.affine.point(6., 2.);
    // P(26,18) = (32,24) + 2 R(-90°) ((26,18) - (32,24)).
    assert!((projected.0 - 20.).abs() < 1e-10 && (projected.1 - 36.).abs() < 1e-10);
}

#[cfg(feature = "gpu")]
#[test]
fn scene34_anchor_cpu_and_metal_match_for_masks_cameras_and_reuse() {
    let mut layer = rect("pivot", 20., 16., 0., [1.; 4]);
    layer["content"] = json!({"type":"rect","width":12,"height":4});
    layer["mask"] = json!({"content":{"type":"rect","width":12,"height":4},
        "transform":{"x":20,"y":16,"rotation_degrees":90,"anchor":[6,2]}});
    let mut value = scene(vec![]);
    value.schema_version = 34;
    // Read the new fields only after selecting their schema version.
    let mut source = serde_json::to_value(&value).unwrap();
    source["layers"] = json!([layer]);
    value = rve_scene::parse_scene_bytes(&serde_json::to_vec(&source).unwrap()).unwrap();
    value.layers[0].depth = None;
    value.layers[0].transform.anchor = Some([6., 2.]);
    value.layers[0].transform.rotation_degrees = 90.;
    let mut cpu = renderer(&value, Backend::Cpu);
    let mut gpu = renderer(&value, Backend::Gpu);
    assert!(gpu.gpu_adapter_info().unwrap().contains("Metal"));
    for with_camera in [false, true, false] {
        value.camera = if with_camera {
            let mut camera: rve_scene::Camera = serde_json::from_value(camera()).unwrap();
            camera.zoom = 2.;
            camera.roll_degrees = 90.;
            Some(camera)
        } else {
            None
        };
        let expected = cpu.render(&value, 0).unwrap();
        let actual = gpu.render(&value, 0).unwrap();
        assert!(expected.rgba.chunks_exact(4).any(|pixel| pixel[3] == 255));
        for (cpu, gpu) in expected.rgba.iter().zip(&actual.rgba) {
            assert!(cpu.abs_diff(*gpu) <= 2, "CPU {cpu}, GPU {gpu}");
        }
    }
}

#[test]
fn scene34_aligned_anchor_uses_exact_pixel_canvas_quarter_turn() {
    let mut value = serde_json::to_value(scene(vec![])).unwrap();
    value["schema_version"] = json!(34);
    value.as_object_mut().unwrap().remove("camera");
    value["output"] = json!({"pixel_canvas":{"cell_px":[1,1],
        "palette":{"colors":[[0,0,0,255],[255,255,255,255]]}}});
    value["layers"] = json!([{"id":"pivot","content":{"type":"rect","width":12,"height":4},
        "color":[1,1,1,1],"transform":{"x":20,"y":16,"rotation_degrees":90,"anchor":[6,2]}}]);
    let value = rve_scene::parse_scene_bytes(&serde_json::to_vec(&value).unwrap()).unwrap();
    #[cfg(feature = "gpu")]
    let backends = [Backend::Cpu, Backend::Gpu];
    #[cfg(not(feature = "gpu"))]
    let backends = [Backend::Cpu];
    for backend in backends {
        let image = renderer(&value, backend).render(&value, 0).unwrap();
        // Integer anchor and quarter turn place this interior exactly on the pixel lattice.
        assert_eq!(pixel(&image, 25, 13), [255; 4]);
        assert_eq!(pixel(&image, 21, 17), [0; 4]);
    }
}
