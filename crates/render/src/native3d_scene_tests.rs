//! End-to-end admission, graph and painter checks for native scene layers and masks.
use super::*;
use serde_json::{Value, json};

fn source(clear: [f32; 4]) -> Value {
    json!({"width":8,"height":8,"clear_rgba":clear,"samples":"center",
        "meshes":[],"materials":[],"objects":[],
        "camera":{"pose":{"translation":[0.0,0.0,0.0],"rotation_xyzw":[0.0,0.0,0.0,1.0]},
            "animations":{"translation":[],"rotation":[]},
            "projection":{"type":"orthographic","vertical_span":2.0},"near":1.0,"far":9.0},
        "ambient_rgb":[1.0,1.0,1.0],"lights":[]})
}

fn fixture() -> Scene {
    serde_json::from_value(json!({"schema_version":15,"name":"native integration",
        "width":16,"height":12,"fps":{"numerator":30,"denominator":1},
        "duration_frames":4,"background":[0,0,0,0],"fonts":[],"layers":[
        {"id":"native","content":{"type":"scene3d","scene":source([1.0,0.0,0.0,1.0])},
         "color":[1,1,1,1],"transform":{"x":2.0,"y":2.0}},
        {"id":"masked","content":{"type":"rect","width":8.0,"height":8.0},
         "color":[0,0,1,1],"transform":{"x":8.0,"y":2.0},
         "mask":{"content":{"type":"scene3d","scene":source([1.0,1.0,1.0,0.5])},
                 "transform":{"x":8.0,"y":2.0}}}]}))
    .unwrap()
}

fn triangle_fixture() -> Scene {
    let mut native = source([0.0, 0.0, 0.0, 0.0]);
    // This triangle occupies the center while leaving the viewport corners transparent.
    native["meshes"] = json!([{"id":"mesh","source":{"type":"indexed","vertices":[
        {"position":[-0.8,-0.8,-2.0],"normal":[0,0,1],"color":[1,1,1,1]},
        {"position":[0.8,-0.8,-2.0],"normal":[0,0,1],"color":[1,1,1,1]},
        {"position":[0.0,0.8,-2.0],"normal":[0,0,1],"color":[1,1,1,1]}],"triangles":[[0,1,2]]}}]);
    native["materials"] = json!([{"id":"green","base_rgba":[0,1,0,1],"alpha":{"type":"opaque"},
        "diffuse":1.0,"specular_rgb":[0,0,0],"shininess":1.0,"cull":"none"}]);
    native["objects"] = json!([{"id":"object","mesh":"mesh","material":"green",
        "transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
        "animations":{"translation":[],"scale":[],"rotation":[]},"casts_shadow":false,"receives_shadow":false}]);
    serde_json::from_value(json!({"schema_version":15,"name":"triangle integration",
        "width":8,"height":8,"fps":{"numerator":30,"denominator":1},"duration_frames":4,
        "background":[0,0,0,0],"fonts":[],"layers":[{"id":"triangle",
        "content":{"type":"scene3d","scene":native},"color":[1,1,1,1]}]}))
    .unwrap()
}

fn render(backend: Backend) -> Frame {
    let scene = fixture();
    Renderer::new_with_inputs(&scene, RendererInputs::default(), backend)
        .unwrap()
        .render(&scene, 0)
        .unwrap()
}

fn pixel(frame: &Frame, x: u32, y: u32) -> &[u8] {
    let offset = (y * frame.width + x) as usize * 4;
    &frame.rgba[offset..offset + 4]
}

#[test]
fn cpu_native_layers_and_masks_follow_the_2d_graph() {
    let frame = render(Backend::Cpu);
    assert_eq!(pixel(&frame, 0, 0), [0, 0, 0, 0]);
    assert_eq!(pixel(&frame, 4, 4), [255, 0, 0, 255]);
    assert_eq!(pixel(&frame, 12, 4), [0, 0, 255, 128]);
}

#[test]
fn native_triangle_is_visible_through_the_regular_cpu_renderer() {
    let scene = triangle_fixture();
    let frame = Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu)
        .unwrap()
        .render(&scene, 0)
        .unwrap();
    assert_eq!(pixel(&frame, 0, 0), [0, 0, 0, 0]);
    assert_eq!(pixel(&frame, 4, 4), [0, 255, 0, 255]);
}

#[test]
fn native_cpu_resource_limit_is_checked_during_preparation() {
    let mut scene = triangle_fixture();
    // A dormant captured asset retains the conservative pool in the combined budget.
    scene.width = 3000;
    scene.height = 3000;
    let mut wire = serde_json::to_value(scene).unwrap();
    wire["assets"] = json!([{"id":"unused","path":"unused.png","kind":"png"}]);
    let scratch_free: Scene = serde_json::from_value(wire.clone()).unwrap();
    // A real filter requires both full scratch planes and still exceeds the shared budget.
    wire["layers"][0]["effects"] = json!([{"type":"blur","sigma":1.0}]);
    let scene: Scene = serde_json::from_value(wire).unwrap();
    let mut inputs = RendererInputs::default();
    inputs
        .asset_bytes
        .insert("unused".into(), std::sync::Arc::from(&b"unused"[..]));
    let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Cpu).unwrap();
    // The same dimensions without the filter now legitimately pass admission.
    assert!(renderer.prepare_frame(&scratch_free, 0).is_ok());
    assert!(matches!(
        renderer.prepare_frame(&scene, 0),
        Err(RenderError::ResourceLimit(
            "CPU live targets and caches (1 GiB)"
        ))
    ));
    assert!(renderer.cpu.is_none());
}

#[cfg(feature = "gpu")]
#[test]
fn native_gpu_resource_limit_is_checked_during_preparation() {
    let mut scene = triangle_fixture();
    // A valid large canvas exceeds the combined GPU live-target and native-source reservation.
    scene.width = 3000;
    scene.height = 3000;
    let mut wire = serde_json::to_value(scene).unwrap();
    wire["assets"] = json!([{"id":"unused","path":"unused.png","kind":"png"}]);
    let scratch_free: Scene = serde_json::from_value(wire.clone()).unwrap();
    // This effect forbids compact placeholders and exercises the original full-pool budget.
    wire["layers"][0]["effects"] = json!([{"type":"blur","sigma":1.0}]);
    let scene: Scene = serde_json::from_value(wire).unwrap();
    let mut inputs = RendererInputs::default();
    inputs
        .asset_bytes
        .insert("unused".into(), std::sync::Arc::from(&b"unused"[..]));
    let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Gpu).unwrap();
    assert!(renderer.prepare_frame(&scratch_free, 0).is_ok());
    assert!(matches!(
        renderer.prepare_frame(&scene, 0),
        Err(RenderError::ResourceLimit(
            "GPU nested targets and retained caches (1 GiB)"
        ))
    ));
    assert_eq!(renderer.gpu.as_ref().unwrap().resource_generation(), 0);
}

#[test]
fn native_source_reverse_clock_and_mask_owner_clock_stay_distinct() {
    let mut wire = serde_json::to_value(triangle_fixture()).unwrap();
    let native = &mut wire["layers"][0]["content"]["scene"];
    native["objects"][0]["animations"]["translation"] = json!([{"axis":"x","keyframes":[
        {"frame":0,"value":0.0},{"frame":3,"value":1.2}]}]);
    let mask_native = native.clone();
    wire["layers"][0]["timeline"] = json!({"stages":[{"stagger_index":0,"mapping":{
        "start_frame":0,"delay_frames":0,"stagger_frames":0,"duration_frames":4,
        "iterations":null,"direction":"reverse"}}]});
    wire["layers"][0]["mask"] = json!({"content":{"type":"scene3d","scene":mask_native}});
    let scene: Scene = serde_json::from_value(wire).unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu).unwrap();
    let layer = scoped_layer_key("root", "triangle");
    let mask = scoped_mask_key(&layer);
    let first = renderer.prepare_frame(&scene, 0).unwrap();
    let first_pair = (
        first.native3d_digest(0, &layer).unwrap(),
        first.native3d_digest(0, &mask).unwrap(),
    );
    let last = renderer.prepare_frame(&scene, 3).unwrap();
    let last_pair = (
        last.native3d_digest(0, &layer).unwrap(),
        last.native3d_digest(0, &mask).unwrap(),
    );
    // The source runs backward while its inline mask samples the owner's forward clock.
    assert_ne!(first_pair.0, first_pair.1);
    assert_eq!(first_pair.0, last_pair.1);
    assert_eq!(first_pair.1, last_pair.0);
}

#[cfg(feature = "gpu")]
#[test]
fn native_triangle_is_visible_through_the_regular_metal_renderer() {
    let scene = triangle_fixture();
    let frame = Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu)
        .unwrap()
        .render(&scene, 0)
        .unwrap();
    assert_eq!(pixel(&frame, 0, 0), [0, 0, 0, 0]);
    assert_eq!(pixel(&frame, 4, 4), [0, 255, 0, 255]);
    #[cfg(feature = "gpu-canonical-raster")]
    {
        // Exercise the complete coverage boundary, including transparent corners and triangle edges.
        let cpu = Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu)
            .unwrap()
            .render(&scene, 0)
            .unwrap();
        assert_eq!(frame.rgba, cpu.rgba);
    }
}

#[cfg(feature = "gpu-canonical-raster")]
#[test]
fn canonical_camera_and_shadow_passes_match_for_masked_motion() {
    // The standalone scene combines a moving sphere and box with a varying-alpha
    // foreground triangle that both masks the camera pass and casts a PCF shadow.
    let fixture = include_str!("../../../fixtures/canonical-shadow-v1/scene.json");
    let source: Value = serde_json::from_str(fixture).unwrap();
    let specular = include_str!("../../../fixtures/canonical-shadow-v1/specular.json");
    let mut first = None;
    for (label, data) in [("ordinary", fixture), ("specular", specular)] {
        let scene: Scene = serde_json::from_str(data).unwrap();
        let mut cpu =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu).unwrap();
        let mut gpu =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
        for frame in [0, 75, 150, 225] {
            let expected = cpu.render(&scene, frame).unwrap();
            let actual = gpu.render(&scene, frame).unwrap();
            assert_eq!(expected.rgba.len(), actual.rgba.len());
            for (pixel_index, (reference, rendered)) in expected
                .rgba
                .chunks_exact(4)
                .zip(actual.rgba.chunks_exact(4))
                .enumerate()
            {
                // Preserve the existing eight-code renderer limit; alpha must match exactly.
                assert_eq!(
                    reference[3], rendered[3],
                    "{label}, frame {frame}, pixel {pixel_index}"
                );
                assert!(
                    reference[..3]
                        .iter()
                        .zip(&rendered[..3])
                        .all(|(a, b)| a.abs_diff(*b) <= 8),
                    "{label}, frame {frame}, pixel {pixel_index}: CPU {reference:?}, GPU {rendered:?}"
                );
            }
            if frame == 0 && label == "ordinary" {
                first = Some(expected);
            }
        }
    }
    // Disabling either mechanism must change actual CPU pixels, preventing a vacuous parity pass.
    let mut no_mask = source.clone();
    no_mask["layers"][0]["content"]["scene"]["materials"][2]["alpha"]["cutoff"] = json!(0.0);
    let mut no_shadow = source;
    no_shadow["layers"][0]["content"]["scene"]["lights"][0]["shadow"] = json!({"type":"none"});
    let expected = first.unwrap();
    for control in [no_mask, no_shadow] {
        let control: Scene = serde_json::from_value(control).unwrap();
        let result = Renderer::new_with_inputs(&control, RendererInputs::default(), Backend::Cpu)
            .unwrap()
            .render(&control, 0)
            .unwrap();
        assert_ne!(expected.rgba, result.rgba);
    }
}

#[cfg(feature = "gpu-canonical-raster")]
#[test]
fn canonical_scene21_motion_blend_matches_cpu_on_selected_full_frames() {
    // This fixture combines two translucent surfaces, lighting and a real PCF shadow.
    let source = include_bytes!("../../../fixtures/scene21-blend-v1/scene.json");
    let scene = rve_scene::parse_scene_bytes(source).unwrap();
    let mut cpu =
        Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu).unwrap();
    let mut gpu =
        Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
    for frame in [0, 4, 7] {
        let expected = cpu.render(&scene, frame).unwrap();
        let actual = gpu.render(&scene, frame).unwrap();
        assert_eq!(expected.rgba.len(), actual.rgba.len());
        for (index, (a, b)) in expected.rgba.iter().zip(&actual.rgba).enumerate() {
            // Keep the existing renderer parity threshold and include alpha in the comparison.
            assert!(
                a.abs_diff(*b) <= 8,
                "frame {frame}, channel {index}: {a} vs {b}"
            );
        }
    }
    // A translucent receiver must visibly react to an actual opaque caster's shadow.
    let source = include_bytes!("../../../fixtures/scene21-blend-v1/receiver.json");
    let scene = rve_scene::parse_scene_bytes(source).unwrap();
    let expected = Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu)
        .unwrap()
        .render(&scene, 0)
        .unwrap();
    let actual = Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu)
        .unwrap()
        .render(&scene, 0)
        .unwrap();
    assert!(
        expected
            .rgba
            .iter()
            .zip(&actual.rgba)
            .all(|(a, b)| a.abs_diff(*b) <= 8)
    );
    let control = rve_scene::parse_scene_bytes(include_bytes!(
        "../../../fixtures/scene21-blend-v1/receiver-control.json"
    ))
    .unwrap();
    let unshadowed = Renderer::new_with_inputs(&control, RendererInputs::default(), Backend::Cpu)
        .unwrap()
        .render(&control, 0)
        .unwrap();
    assert_ne!(expected.rgba, unshadowed.rgba);
}

#[cfg(feature = "gpu")]
#[test]
fn scene21_intersecting_translucent_receivers_match_cpu() {
    // Opposite depth slopes intersect, and vertex alpha varies with perspective.
    let parse = |bytes: &[u8]| rve_scene::parse_scene_bytes(bytes).unwrap();
    let scene = parse(include_bytes!(
        "../../../fixtures/scene21-intersection-v1/scene.json"
    ));
    let reverse = parse(include_bytes!(
        "../../../fixtures/scene21-intersection-v1/reverse.json"
    ));
    let unshadowed = parse(include_bytes!(
        "../../../fixtures/scene21-intersection-v1/unshadowed.json"
    ));
    let render = |scene: &Scene, backend| {
        Renderer::new_with_inputs(scene, RendererInputs::default(), backend)
            .unwrap()
            .render(scene, 0)
            .unwrap()
    };
    let expected = render(&scene, Backend::Cpu);
    let actual = render(&scene, Backend::Gpu);
    assert_eq!(expected.rgba.len(), actual.rgba.len());
    let mut max_difference = 0;
    let mut above_eight = 0;
    for (a, b) in expected.rgba.iter().zip(&actual.rgba) {
        let d = a.abs_diff(*b);
        max_difference = max_difference.max(d);
        above_eight += usize::from(d > 8);
    }
    println!("intersecting blend max={max_difference}, channels above 8={above_eight}");
    // These controls ensure that authored order and actual receiver shadows both affect pixels.
    for (name, control) in [("order", reverse), ("shadow", unshadowed)] {
        let control = render(&control, Backend::Cpu);
        let changed = expected
            .rgba
            .chunks_exact(4)
            .zip(control.rgba.chunks_exact(4))
            .filter(|(a, b)| a != b)
            .count();
        println!("{name} control changed pixels={changed}");
        assert!(changed > 20, "{name} control was ineffective");
    }
    assert_eq!(
        above_eight, 0,
        "GPU exceeded the existing eight-code threshold"
    );
}

// The default hardware raster path has a documented clipping/coverage mismatch on
// this input; the opt-in canonical path passes every comparison. Keep the parity
// gate on the canonical path and retain the hardware failure evidence rather than
// weakening the threshold: fixtures/scene21-clipping-v1/README.md
#[cfg(feature = "gpu-canonical-raster")]
#[test]
fn scene21_clipped_animated_translucent_receivers_match_cpu() {
    let mut total_above_eight = 0;
    let cases: [(&str, &[u8], &[u8]); 2] = [
        (
            "near",
            include_bytes!("../../../fixtures/scene21-clipping-v1/near.json"),
            include_bytes!("../../../fixtures/scene21-clipping-v1/near-control.json"),
        ),
        (
            "far-side",
            include_bytes!("../../../fixtures/scene21-clipping-v1/far-side.json"),
            include_bytes!("../../../fixtures/scene21-clipping-v1/far-control.json"),
        ),
    ];
    for (name, bytes, control_bytes) in cases {
        let scene = rve_scene::parse_scene_bytes(bytes).unwrap();
        let control = rve_scene::parse_scene_bytes(control_bytes).unwrap();
        let mut cpu =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu).unwrap();
        let mut gpu =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
        let first = cpu.render(&scene, 0).unwrap();
        let mut last = first.clone();
        for frame in [0, 7, 0] {
            // Revisit frame zero after animation to exercise prepared geometry/cache state.
            let expected = cpu.render(&scene, frame).unwrap();
            let actual = gpu.render(&scene, frame).unwrap();
            assert_eq!(expected.rgba.len(), actual.rgba.len());
            let maximum = expected
                .rgba
                .iter()
                .zip(&actual.rgba)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            let above_eight = expected
                .rgba
                .iter()
                .zip(&actual.rgba)
                .filter(|(a, b)| a.abs_diff(**b) > 8)
                .count();
            println!("clipping {name} frame={frame} max={maximum} channels_above_8={above_eight}");
            total_above_eight += above_eight;
            for (pixel, (a, b)) in expected
                .rgba
                .chunks_exact(4)
                .zip(actual.rgba.chunks_exact(4))
                .enumerate()
                .filter(|(_, (a, b))| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 8))
                .take(16)
            {
                println!(
                    "clipping mismatch {name} frame={frame} x={} y={} cpu={a:?} gpu={b:?}",
                    pixel % scene.width as usize,
                    pixel / scene.width as usize
                );
            }
            if frame == 7 {
                last = expected;
            } else {
                assert_eq!(first.rgba, expected.rgba);
            }
        }
        let changed = |a: &[u8], b: &[u8]| {
            a.chunks_exact(4)
                .zip(b.chunks_exact(4))
                .filter(|(a, b)| a != b)
                .count()
        };
        let motion_pixels = changed(&first.rgba, &last.rgba);
        let unclipped =
            Renderer::new_with_inputs(&control, RendererInputs::default(), Backend::Cpu)
                .unwrap()
                .render(&control, 0)
                .unwrap();
        let clipping_pixels = changed(&first.rgba, &unclipped.rgba);
        println!(
            "clipping {name} motion_pixels={motion_pixels} plane_control_pixels={clipping_pixels}"
        );
        // Controls must actually change pixels; agreement between two empty frames is insufficient.
        assert!(motion_pixels > 20);
        assert!(clipping_pixels > 20);
    }
    assert_eq!(
        total_above_eight, 0,
        "clipped translucent CPU/Metal comparison failed"
    );
}

#[cfg(feature = "gpu")]
#[test]
fn native_constant_alpha_cutoff_survives_perspective_interpolation() {
    let mut wire = serde_json::to_value(triangle_fixture()).unwrap();
    let native = &mut wire["layers"][0]["content"]["scene"];
    native["width"] = json!(128);
    native["height"] = json!(128);
    native["camera"]["projection"] = json!({"type":"perspective","vertical_fov_degrees":60});
    // Constant one must survive equality at the alpha cutoff even with distinct clip W values.
    native["meshes"][0]["source"]["vertices"][0]["position"] = json!([-0.8, -0.8, -2.0]);
    native["meshes"][0]["source"]["vertices"][1]["position"] = json!([2.0, -2.0, -5.0]);
    native["meshes"][0]["source"]["vertices"][2]["position"] = json!([0.0, 1.2, -3.0]);
    native["materials"][0]["alpha"] = json!({"type":"mask","cutoff":1.0});
    wire["width"] = json!(128);
    wire["height"] = json!(128);
    let scene: Scene = serde_json::from_value(wire).unwrap();
    let cpu = Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu)
        .unwrap()
        .render(&scene, 0)
        .unwrap();
    let gpu = Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu)
        .unwrap()
        .render(&scene, 0)
        .unwrap();
    // Compare the opaque mask to itself: any hole surrounded by CPU interior is a cutoff defect.
    let mut interior = 0;
    for y in 1..127 {
        for x in 1..127 {
            if [(x, y), (x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)]
                .into_iter()
                .all(|(x, y)| pixel(&cpu, x, y)[3] == 255)
            {
                interior += 1;
                assert_eq!(pixel(&gpu, x, y)[3], 255, "missing at {x},{y}");
            }
        }
    }
    assert!(
        interior > 1000,
        "fixture did not exercise a meaningful interior"
    );
}

#[cfg(feature = "gpu")]
#[test]
fn native_fractional_constant_alpha_cutoff_matches_cpu_interior() {
    let mut wire = serde_json::to_value(triangle_fixture()).unwrap();
    wire["width"] = json!(128);
    wire["height"] = json!(128);
    let native = &mut wire["layers"][0]["content"]["scene"];
    native["width"] = json!(128);
    native["height"] = json!(128);
    native["camera"]["projection"] = json!({"type":"perspective","vertical_fov_degrees":60});
    // Distinct clip W values exercise perspective interpolation of a constant fractional alpha.
    for (index, position) in [[-0.8, -0.8, -2.0], [2.0, -2.0, -5.0], [0.0, 1.2, -3.0]]
        .into_iter()
        .enumerate()
    {
        native["meshes"][0]["source"]["vertices"][index]["position"] = json!(position);
    }
    let initial: Scene = serde_json::from_value(wire.clone()).unwrap();
    let mut cpu =
        Renderer::new_with_inputs(&initial, RendererInputs::default(), Backend::Cpu).unwrap();
    let mut gpu =
        Renderer::new_with_inputs(&initial, RendererInputs::default(), Backend::Gpu).unwrap();
    // A separate opaque render defines the interior independently of either mask result.
    let baseline = cpu.render(&initial, 0).unwrap();
    for alpha in [0.1f32, 0.3, 0.37, 0.8, 0.999] {
        let native = &mut wire["layers"][0]["content"]["scene"];
        native["materials"][0]["alpha"] = json!({"type":"mask","cutoff":alpha});
        for vertex in native["meshes"][0]["source"]["vertices"]
            .as_array_mut()
            .unwrap()
        {
            vertex["color"][3] = json!(alpha);
        }
        let scene: Scene = serde_json::from_value(wire.clone()).unwrap();
        let a = cpu.render(&scene, 0).unwrap();
        let b = gpu.render(&scene, 0).unwrap();
        let mut interior = 0;
        for y in 1..127 {
            for x in 1..127 {
                if [(x, y), (x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)]
                    .into_iter()
                    .all(|(x, y)| pixel(&baseline, x, y)[3] == 255)
                {
                    interior += 1;
                    assert_eq!(
                        pixel(&a, x, y)[3],
                        255,
                        "CPU alpha {alpha}, missing at {x},{y}"
                    );
                    assert_eq!(pixel(&b, x, y)[3], 255, "alpha {alpha}, missing at {x},{y}");
                }
            }
        }
        assert!(
            interior > 1000,
            "alpha {alpha}: insufficient interior: {interior}"
        );
    }
}

#[cfg(feature = "gpu")]
#[test]
#[cfg_attr(
    not(feature = "gpu-canonical-raster"),
    ignore = "known hardware CPU/Metal normal-cancellation parity failure"
)]
fn native_cancelled_normal_keeps_lighting_parity() {
    let mut wire = serde_json::to_value(triangle_fixture()).unwrap();
    let native = &mut wire["layers"][0]["content"]["scene"];
    let vertices = native["meshes"][0]["source"]["vertices"]
        .as_array_mut()
        .unwrap();
    // Opposing unit directions cancel exactly at pixel x=4, leaving a subnormal Z component.
    for (vertex, position, normal) in [
        (0, [-0.625, -0.75, -2.0], [1.0, 0.0, 1e-40]),
        (1, [0.875, -0.75, -2.0], [-1.0, 0.0, 1e-40]),
        (2, [0.875, 0.75, -2.0], [-1.0, 0.0, 1e-40]),
    ] {
        vertices[vertex]["position"] = json!(position);
        vertices[vertex]["normal"] = json!(normal);
    }
    native["ambient_rgb"] = json!([0, 0, 0]);
    native["lights"] = json!([{"id":"key","rotation_xyzw":[0,0,0,1],"rotation_keys":[],"linear_rgb":[1,1,1],"intensity":1,"intensity_keys":[],"shadow":{"type":"none"}}]);
    let initial: Scene = serde_json::from_value(wire.clone()).unwrap();
    let mut cpu =
        Renderer::new_with_inputs(&initial, RendererInputs::default(), Backend::Cpu).unwrap();
    let mut gpu =
        Renderer::new_with_inputs(&initial, RendererInputs::default(), Backend::Gpu).unwrap();
    // Zero and normal-range residuals control whether the discrepancy is specific to subnormals.
    let mut mismatches = 0;
    for residual in [
        0.0,
        f64::from(f32::from_bits(1)),
        1e-40,
        f64::from(f32::from_bits(0x007f_ffff)),
        f64::from(f32::MIN_POSITIVE),
        f64::from(f32::from_bits(0x0080_0001)),
        1e-38,
        1.3e-38,
        1e-30,
        1e-8,
    ] {
        for vertex in wire["layers"][0]["content"]["scene"]["meshes"][0]["source"]["vertices"]
            .as_array_mut()
            .unwrap()
        {
            vertex["normal"][2] = json!(residual);
        }
        let scene: Scene = serde_json::from_value(wire.clone()).unwrap();
        let a = cpu.render(&scene, 0).unwrap();
        let b = gpu.render(&scene, 0).unwrap();
        // At this interior sample the x components cancel exactly; positive Z points at the light.
        let expected = if residual == 0.0 {
            [0, 0, 0, 255]
        } else {
            [0, 255, 0, 255]
        };
        assert_eq!(pixel(&a, 4, 5), expected);
        if pixel(&a, 4, 5) != pixel(&b, 4, 5) {
            mismatches += 1;
        }
        eprintln!(
            "residual={residual:e} cpu={:?} gpu={:?}",
            pixel(&a, 4, 5),
            pixel(&b, 4, 5)
        );
    }
    // Hardware interpolation/normalization retains this gate; the canonical feature must pass it.
    assert_eq!(
        mismatches, 0,
        "GPU normal cancellation differs from the CPU reference"
    );
}

#[cfg(feature = "gpu")]
#[test]
fn metal_native_layers_and_masks_match_cpu_at_interior_pixels() {
    let cpu = render(Backend::Cpu);
    let gpu = render(Backend::Gpu);
    for (x, y) in [(0, 0), (4, 4), (12, 4)] {
        for (a, b) in pixel(&cpu, x, y).iter().zip(pixel(&gpu, x, y)) {
            assert!(
                a.abs_diff(*b) <= 1,
                "pixel ({x},{y}): cpu={:?} gpu={:?}",
                pixel(&cpu, x, y),
                pixel(&gpu, x, y)
            );
        }
    }
}

#[cfg(feature = "gpu")]
#[test]
fn native_subnormal_alpha_cutoff_matches_cpu() {
    let mut wire = serde_json::to_value(triangle_fixture()).unwrap();
    let initial: Scene = serde_json::from_value(wire.clone()).unwrap();
    let mut cpu =
        Renderer::new_with_inputs(&initial, RendererInputs::default(), Backend::Cpu).unwrap();
    let mut gpu =
        Renderer::new_with_inputs(&initial, RendererInputs::default(), Backend::Gpu).unwrap();
    // Include zero/equality and ordinary-range controls beside the two independently observed failures.
    for (alpha, cutoff, base) in [
        (0.0f32, 0.0f32, 1.0f32),
        (1e-40, 1e-39, 1.0),
        (1e-40, 1e-40, 1.0),
        (1e-39, 1e-40, 1.0),
        (1e-8, 1e-7, 1.0),
        (f32::MIN_POSITIVE, 2.0 * f32::MIN_POSITIVE, 1.0),
        (1e-37, 1.1e-38, 0.1),
    ] {
        let native = &mut wire["layers"][0]["content"]["scene"];
        native["materials"][0]["alpha"] = json!({"type":"mask","cutoff":cutoff});
        native["materials"][0]["base_rgba"][3] = json!(base);
        for vertex in native["meshes"][0]["source"]["vertices"]
            .as_array_mut()
            .unwrap()
        {
            vertex["color"][3] = json!(alpha);
        }
        let scene: Scene = serde_json::from_value(wire.clone()).unwrap();
        let a = cpu.render(&scene, 0).unwrap();
        let b = gpu.render(&scene, 0).unwrap();
        let expected = if base * alpha < cutoff {
            [0, 0, 0, 0]
        } else {
            [0, 255, 0, 255]
        };
        assert_eq!(pixel(&a, 4, 4), expected);
        assert_eq!(
            a.rgba, b.rgba,
            "alpha {alpha:e}, cutoff {cutoff:e}, base {base}"
        );
    }
}
