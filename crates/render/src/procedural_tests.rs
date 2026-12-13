use super::*;
use serde_json::{Value, json};

fn scene(layer: Value) -> Scene {
    serde_json::from_value(
        json!({"schema_version":3,"name":"procedural numeric","width":32,"height":32,
        "fps":{"numerator":60,"denominator":1},"duration_frames":16,"seed":2026,
        "background":[0.0,0.0,0.0,0.0],"fonts":[],"layers":[layer]}),
    )
    .unwrap()
}

fn emitter() -> Value {
    json!({"seed":42,"start_frame":0,"interval_frames":3,"burst_count":4,"lifetime_frames":8,
        "emissions":null,"origin":[8.0,12.0],"position_spread":[2.0,2.0],
        "velocity_min":[0.5,-0.25],"velocity_max":[1.0,0.5],"acceleration":[0.0,0.03]})
}

fn particles() -> Value {
    json!({"id":"particles","content":{"type":"particles","emitter":emitter(),"radius":2.25},
        "color":[0.3,0.7,1.0,0.5],"transform":{"opacity":0.5}})
}

fn motion() -> Value {
    json!({"path":{"segments":[{"type":"line","start":[0.0,0.0],"end":[8.0,0.0]}]},
        "start_frame":0,"end_frame":4,"orient_to_path":true})
}

fn renderer(scene: &Scene, backend: Backend) -> Renderer {
    Renderer::new_with_inputs(scene, RendererInputs::default(), backend).unwrap()
}

fn alpha(frame: &Frame, x: u32, y: u32) -> u8 {
    frame.rgba[((y * frame.width + x) * 4 + 3) as usize]
}

#[test]
fn motion_path_adds_to_tracks_holds_endpoints_and_reuses_compilation() {
    let mut scene = scene(
        json!({"id":"moving","content":{"type":"circle","radius":2.0},
        "color":[1.0,1.0,1.0,1.0],"transform":{"x":4.0,"y":8.0},"motion_path":motion()}),
    );
    let mut renderer = renderer(&scene, Backend::Cpu);
    assert_eq!(
        renderer.layer_transform(&scene.layers[0], 0).unwrap().x,
        4.0
    );
    assert_eq!(
        renderer.layer_transform(&scene.layers[0], 2).unwrap().x,
        8.0
    );
    assert_eq!(
        renderer.layer_transform(&scene.layers[0], 9).unwrap().x,
        12.0
    );
    let compiled = Arc::clone(&renderer.procedural.paths[&scoped_layer_key("root", "moving")].1);
    let expected = renderer.render(&scene, 2).unwrap();
    let _ = renderer.render(&scene, 9).unwrap();
    assert_eq!(renderer.render(&scene, 2).unwrap(), expected);
    assert!(Arc::ptr_eq(
        &compiled,
        &renderer.procedural.paths[&scoped_layer_key("root", "moving")].1
    ));
    scene.layers[0]
        .motion_path
        .as_mut()
        .unwrap()
        .path
        .transform
        .matrix[4] = 1.0;
    assert_ne!(renderer.render(&scene, 2).unwrap(), expected);
    assert!(!Arc::ptr_eq(
        &compiled,
        &renderer.procedural.paths[&scoped_layer_key("root", "moving")].1
    ));
}

#[test]
fn reversed_nested_clock_reverses_path_orientation() {
    let mut layer = json!({"id":"moving","content":{"type":"rect","width":3.0,"height":1.0},
        "color":[1.0,1.0,1.0,1.0],"motion_path":motion()});
    layer["timeline"] = json!({"stages":[{"mapping":{"start_frame":0,"delay_frames":0,
        "stagger_frames":0,"duration_frames":5,"iterations":null,"direction":"reverse"},"stagger_index":0}]});
    let scene = scene(layer);
    let mut renderer = renderer(&scene, Backend::Cpu);
    let transform = renderer.layer_transform(&scene.layers[0], 0).unwrap();
    assert_eq!(transform.x, 8.0);
    assert!((transform.rotation_degrees.abs() - 180.0).abs() < 1e-12);
    assert_eq!(
        renderer.layer_transform(&scene.layers[0], 4).unwrap().x,
        0.0
    );
}

#[test]
fn coincident_particles_union_before_color_and_opacity_once() {
    let mut layer = particles();
    layer["content"]["emitter"]["position_spread"] = json!([0.0, 0.0]);
    layer["content"]["emitter"]["velocity_min"] = json!([0.0, 0.0]);
    layer["content"]["emitter"]["velocity_max"] = json!([0.0, 0.0]);
    layer["content"]["emitter"]["burst_count"] = json!(17);
    let scene = scene(layer.clone());
    let frame = renderer(&scene, Backend::Cpu).render(&scene, 0).unwrap();
    assert_eq!(alpha(&frame, 8, 12), 64);
    #[cfg(feature = "gpu")]
    {
        let metal = renderer(&scene, Backend::Gpu).render(&scene, 0).unwrap();
        assert_eq!(alpha(&metal, 8, 12), 64);
        assert!(
            frame
                .rgba
                .iter()
                .zip(&metal.rgba)
                .all(|(a, b)| a.abs_diff(*b) <= 1)
        );
    }
    layer["content"] = json!({"type":"circle","radius":2.25});
    layer["transform"] = json!({"x":8.0,"y":12.0,"opacity":0.5});
    let single = super::procedural_tests::scene(layer);
    assert_eq!(
        frame,
        renderer(&single, Backend::Cpu).render(&single, 0).unwrap()
    );
}

#[test]
fn particle_seeds_random_seeks_and_global_mask_clock() {
    let mut scene = scene(particles());
    let mut renderer = renderer(&scene, Backend::Cpu);
    let expected = renderer.render(&scene, 4).unwrap();
    for frame in [15, 0, 11, 2, 4] {
        let _ = renderer.render(&scene, frame).unwrap();
    }
    assert_eq!(renderer.render(&scene, 4).unwrap(), expected);
    scene.seed += 1;
    assert_ne!(renderer.render(&scene, 4).unwrap(), expected);
    let mut layer = json!({"id":"masked","content":{"type":"rect","width":32.0,"height":32.0},
        "color":[1.0,1.0,1.0,1.0],"mask":{"content":{"type":"particles","emitter":emitter(),"radius":2.0}},
        "timeline":{"stages":[{"mapping":{"start_frame":0,"delay_frames":0,"stagger_frames":0,"duration_frames":5,
        "iterations":null,"direction":"reverse"},"stagger_index":0}]}});
    layer["mask"]["content"]["emitter"]["position_spread"] = json!([0.0, 0.0]);
    layer["mask"]["content"]["emitter"]["velocity_min"] = json!([2.0, 0.0]);
    layer["mask"]["content"]["emitter"]["velocity_max"] = json!([2.0, 0.0]);
    let masked = super::procedural_tests::scene(layer);
    let frame = super::procedural_tests::renderer(&masked, Backend::Cpu)
        .render(&masked, 0)
        .unwrap();
    assert_eq!(alpha(&frame, 8, 12), 255);
    assert_eq!(alpha(&frame, 16, 12), 0);
    #[cfg(feature = "gpu")]
    {
        let metal = super::procedural_tests::renderer(&masked, Backend::Gpu)
            .render(&masked, 0)
            .unwrap();
        assert_eq!(alpha(&metal, 8, 12), 255);
        assert_eq!(alpha(&metal, 16, 12), 0);
        assert!(
            frame
                .rgba
                .iter()
                .zip(&metal.rgba)
                .all(|(a, b)| a.abs_diff(*b) <= 1)
        );
    }
}

#[cfg(feature = "gpu")]
#[test]
fn actual_metal_particles_motion_effects_masks_and_random_access_match_cpu() {
    let mut layer = particles();
    layer["motion_path"] = motion();
    layer["effects"] =
        json!([{"type":"glow","sigma":1.0,"color":[0.2,0.5,1.0,0.5],"intensity":0.5}]);
    layer["mask"] =
        json!({"content":{"type":"rect","width":30.0,"height":30.0},"transform":{"opacity":0.75}});
    layer["gradient"] = json!({"type":"linear","start":[0.0,0.0],"end":[32.0,0.0],"stops":[
        {"offset":0.0,"color":[0.8,1.0,1.0,1.0]},{"offset":1.0,"color":[0.2,0.4,1.0,1.0]}]});
    let scene = scene(layer);
    let mut cpu = renderer(&scene, Backend::Cpu);
    let mut gpu = renderer(&scene, Backend::Gpu);
    eprintln!("procedural adapter: {}", gpu.gpu_adapter_info().unwrap());
    let start = std::time::Instant::now();
    let reference = gpu.render(&scene, 4).unwrap();
    for frame in [0, 9, 4, 15, 2, 4] {
        let a = cpu.render(&scene, frame).unwrap();
        let b = gpu.render(&scene, frame).unwrap();
        if frame == 4 {
            assert_eq!(b, reference);
        }
        let max = a
            .rgba
            .iter()
            .zip(&b.rgba)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        let mean = a
            .rgba
            .iter()
            .zip(&b.rgba)
            .map(|(a, b)| f64::from(a.abs_diff(*b)))
            .sum::<f64>()
            / a.rgba.len() as f64;
        let worst = a
            .rgba
            .iter()
            .zip(&b.rgba)
            .enumerate()
            .max_by_key(|(_, (a, b))| a.abs_diff(**b))
            .unwrap()
            .0
            / 4;
        let mut visible_max = 0.0f32;
        let mut alpha_max = 0u8;
        for (a, b) in a.rgba.chunks_exact(4).zip(b.rgba.chunks_exact(4)) {
            alpha_max = alpha_max.max(a[3].abs_diff(b[3]));
            for matte in [0.0, 1.0] {
                for channel in 0..3 {
                    let convert = |p: &[u8]| {
                        linear_to_srgb(
                            srgb_to_linear(f32::from(p[channel]) / 255.0)
                                * (f32::from(p[3]) / 255.0)
                                + matte * (1.0 - f32::from(p[3]) / 255.0),
                        ) * 255.0
                    };
                    visible_max = visible_max.max((convert(a) - convert(b)).abs());
                }
            }
        }
        eprintln!(
            "procedural frame{frame}: rawmax={max} mean={mean} visiblemax={visible_max} alphamax={alpha_max} worst({},{}):{:?}/{:?}",
            worst % 32,
            worst / 32,
            &a.rgba[worst * 4..worst * 4 + 4],
            &b.rgba[worst * 4..worst * 4 + 4]
        );
        assert!(max <= 2, "CPU/GPU procedural coverage/color drift {max}");
        assert!(mean < 0.005);
        assert!(alpha_max <= 1);
        assert!(visible_max <= 1.0);
    }
    eprintln!(
        "procedural seven GPU renders +six CPU comparisons: {:?}",
        start.elapsed()
    );
}

#[cfg(feature = "gpu")]
#[test]
fn actual_metal_cubic_orientation_and_reversed_path_match_cpu() {
    let mut layer = json!({"id":"path","content":{"type":"rect","width":4.0,"height":2.0},
        "color":[0.5,1.0,0.2,0.75],"transform":{"x":8.0,"y":16.0},"motion_path":motion()});
    layer["motion_path"]["path"]["segments"] = json!([{"type":"cubic_bezier","start":[0.0,0.0],
        "control1":[2.0,8.0],"control2":[6.0,-8.0],"end":[8.0,0.0]}]);
    layer["timeline"] = json!({"stages":[{"mapping":{"start_frame":0,"delay_frames":0,"stagger_frames":0,
        "duration_frames":5,"iterations":null,"direction":"alternate_reverse"},"stagger_index":0}]});
    let scene = scene(layer);
    let mut cpu = renderer(&scene, Backend::Cpu);
    let mut gpu = renderer(&scene, Backend::Gpu);
    let first = gpu.render(&scene, 2).unwrap();
    let middle = cpu.layer_transform(&scene.layers[0], 2).unwrap();
    assert!((middle.x - 12.0).abs() < 1e-10);
    assert!((middle.y - 16.0).abs() < 1e-10);
    assert!((middle.rotation_degrees - 126.86989764584402).abs() < 1e-8);
    for frame in [0, 4, 2, 9, 7, 2] {
        let a = cpu.render(&scene, frame).unwrap();
        let b = gpu.render(&scene, frame).unwrap();
        assert!(a.rgba.iter().zip(&b.rgba).all(|(a, b)| a.abs_diff(*b) <= 1));
    }
    assert_eq!(gpu.render(&scene, 2).unwrap(), first);
}
