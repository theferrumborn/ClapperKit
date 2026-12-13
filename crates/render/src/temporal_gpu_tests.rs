//! Actual Metal exposure tests use independent spatial/linear-light expectations.
use crate::{Backend, Frame, Renderer, RendererInputs, Scene};
use serde_json::{Value, json};

fn motion(samples: u8, numerator: u32) -> Value {
    json!({"type":"motion_blur","samples":samples,
        "shutter":{"numerator":numerator,"denominator":1},"boundary":"clamp"})
}

fn moving_scene(samples: u8, numerator: u32, background: [f32; 4], color: [f32; 4]) -> Scene {
    serde_json::from_value(json!({"schema_version":10,"name":"analytic exposure",
        "width":32,"height":8,"fps":{"numerator":60,"denominator":1},
        "duration_frames":8,"seed":0,"background":background,"fonts":[],
        "output":{"temporal":motion(samples,numerator)},
        "layers":[{"id":"moving","color":color,"content":{"type":"rect","width":4,"height":4},
            "transform":{"y":1},"animations":[{"property":"x","keyframes":[
                {"frame":0,"value":0},{"frame":8,"value":64}]}]}]}))
    .unwrap()
}

fn pixel(frame: &Frame, x: u32, y: u32) -> [u8; 4] {
    frame.rgba[((y * frame.width + x) * 4) as usize..][..4]
        .try_into()
        .unwrap()
}

fn coverage(x: u32, y: u32) -> f64 {
    // Integrate overlap([x,x+1],[16+8u,20+8u]) over u=-.5..+.5.
    // Its exact entry/exit knots align with the N=8/16 midpoint bins.
    let row = [1., 3., 5., 7., 8., 8., 8., 8., 7., 5., 3., 1.];
    if (1..5).contains(&y) && (12..24).contains(&x) {
        row[(x - 12) as usize] / 16.
    } else {
        0.
    }
}

fn srgb(linear: f64) -> u8 {
    // Independent standard transfer, applied once after analytical exposure integration.
    let value = if linear <= 0.0031308 {
        12.92 * linear
    } else {
        1.055 * linear.powf(1. / 2.4) - 0.055
    };
    (value.clamp(0., 1.) * 255.).round() as u8
}

#[test]
fn metal_temporal_rectangle_matches_analytic_linear_exposure_with_one_readback() {
    for samples in [8, 16] {
        let scene = moving_scene(samples, 1, [0., 0., 0., 1.], [1.; 4]);
        let mut cpu =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu).unwrap();
        let mut gpu =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
        let reference = cpu.render(&scene, 2).unwrap();
        let actual = gpu.render(&scene, 2).unwrap();
        assert!(gpu.gpu_adapter_info().unwrap().contains("Metal"));
        for y in 0..8 {
            for x in 0..32 {
                let expected = srgb(coverage(x, y));
                for frame in [&reference, &actual] {
                    let p = pixel(frame, x, y);
                    assert_eq!(p[3], 255);
                    for channel in &p[..3] {
                        assert!(
                            channel.abs_diff(expected) <= 2,
                            "N={samples} ({x},{y}) expected={expected} actual={p:?}"
                        );
                    }
                }
            }
        }
        // sRGB screenshot averaging would yield around16 here, rather than the analytical71.
        assert!(pixel(&actual, 12, 2)[0] >= 69);
        let backend = gpu.gpu.as_ref().unwrap();
        assert_eq!(backend.readback_count(), 1);
        assert_eq!(backend.temporal_sample_count(), u64::from(samples));
        assert_eq!(backend.temporal_buffer_bytes(), 32 * 8 * 16);
        assert!(backend.peak_owned_bytes() <= super::MAX_OWNED_GPU_BYTES);
    }
}

#[test]
fn metal_translucent_exposure_preserves_straight_color_and_alpha_support() {
    let scene = moving_scene(8, 1, [0.; 4], [1., 0., 0., 0.5]);
    let mut gpu =
        Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
    let frame = gpu.render(&scene, 2).unwrap();
    let mut alpha_area = 0.;
    for y in 0..8 {
        for x in 0..32 {
            let p = pixel(&frame, x, y);
            let expected = (coverage(x, y) * 0.5 * 255.).round() as u8;
            assert!(p[3].abs_diff(expected) <= 1, "({x},{y}) {p:?}");
            if expected > 0 {
                assert_eq!(&p[..3], &[255, 0, 0]);
            } else {
                assert_eq!(p, [0; 4]);
            }
            alpha_area += f64::from(p[3]) / 255.;
        }
    }
    // Area16 times source opacity. The bound includes all output alpha quantization bins.
    assert!((alpha_area - 8.).abs() < 0.1);
    assert_eq!(gpu.gpu.as_ref().unwrap().readback_count(), 1);
}

#[test]
fn metal_zero_shutter_is_exact_and_releases_exposure_storage_when_modes_change() {
    let mut scene = moving_scene(8, 1, [0., 0., 0., 1.], [1.; 4]);
    let mut gpu =
        Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
    gpu.render(&scene, 2).unwrap();
    assert_eq!(
        gpu.gpu.as_ref().unwrap().temporal_buffer_bytes(),
        32 * 8 * 16
    );
    scene.output.as_mut().unwrap().temporal = Some(serde_json::from_value(motion(16, 0)).unwrap());
    let zero = gpu.render(&scene, 2).unwrap();
    assert_eq!(gpu.gpu.as_ref().unwrap().temporal_buffer_bytes(), 0);
    assert_eq!(gpu.gpu.as_ref().unwrap().temporal_sample_count(), 1);
    scene.output.as_mut().unwrap().temporal = None;
    let integral = gpu.render(&scene, 2).unwrap();
    assert_eq!(zero, integral);
    assert_eq!(gpu.gpu.as_ref().unwrap().temporal_buffer_bytes(), 0);
    assert_eq!(gpu.gpu.as_ref().unwrap().readback_count(), 3);
    scene.output.as_mut().unwrap().temporal = Some(serde_json::from_value(motion(8, 1)).unwrap());
    scene.width = 40;
    gpu.render(&scene, 2).unwrap();
    assert_eq!(
        gpu.gpu.as_ref().unwrap().temporal_buffer_bytes(),
        40 * 8 * 16
    );
    assert_eq!(gpu.gpu.as_ref().unwrap().readback_count(), 4);
}

#[test]
fn metal_exposure_retains_fractional_motion_above_f64_integer_precision() {
    let scene = moving_scene(8, 1, [0., 0., 0., 1.], [1.; 4]);
    let mut gpu =
        Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
    let expected = gpu.render(&scene, 2).unwrap();
    for base in [(1_u64 << 53) + 17, u64::MAX - 16] {
        let mut shifted = scene.clone();
        shifted.duration_frames = base + 8;
        for key in &mut shifted.layers[0].animations[0].keyframes {
            key.frame += base;
        }
        let actual = gpu.render(&shifted, base + 2).unwrap();
        assert_eq!(actual, expected, "fractional exposure at high base {base}");
        gpu.render(&shifted, base + 3).unwrap();
        assert_eq!(gpu.render(&shifted, base + 2).unwrap(), expected);
        assert_eq!(gpu.gpu.as_ref().unwrap().temporal_sample_count(), 8);
    }
    assert_eq!(gpu.gpu.as_ref().unwrap().readback_count(), 7);
}

#[test]
fn metal_exposure_plane_is_admitted_before_high_resolution_allocation() {
    let mut scene = moving_scene(8, 1, [0., 0., 0., 1.], [1.; 4]);
    scene.width = 3840;
    scene.height = 2160;
    scene.layers.clear();
    // A captured but dormant image keeps the decoded-asset pool reserved; the exposure
    // plane then takes the combined allocation above the owned one-GiB ceiling.
    let mut wire = serde_json::to_value(scene).unwrap();
    wire["assets"] = json!([{"id":"unused","path":"unused.png","kind":"png"}]);
    let scene: Scene = serde_json::from_value(wire).unwrap();
    let mut inputs = RendererInputs::default();
    inputs
        .asset_bytes
        .insert("unused".into(), std::sync::Arc::from(&b"unused"[..]));
    let mut gpu = Renderer::new_with_inputs(&scene, inputs, Backend::Gpu).unwrap();
    assert!(matches!(
        gpu.render(&scene, 2),
        Err(crate::RenderError::ResourceLimit(_))
    ));
    let backend = gpu.gpu.as_ref().unwrap();
    assert_eq!(backend.resource_generation(), 0);
    assert_eq!(backend.temporal_buffer_bytes(), 0);
    assert_eq!(backend.readback_count(), 0);
}

#[test]
fn metal_depth_crossing_inside_shutter_averages_both_painter_orders_in_linear_light() {
    let scene: Scene = serde_json::from_value(json!({"schema_version":10,"name":"depth crossing exposure",
        "width":32,"height":8,"fps":{"numerator":60,"denominator":1},"duration_frames":8,
        "background":[0,0,0,1],"fonts":[],"output":{"temporal":motion(8,1)},
        "camera":{"position":[16,4,-1000],"projection":{"type":"perspective","focal_length_px":1000},
            "near":1,"far":4000,"order":"depth"},
        "layers":[{"id":"red","color":[1,0,0,1],"content":{"type":"rect","width":32,"height":8},
            "depth":{"keyframes":[{"frame":0,"value":-200},{"frame":4,"value":200}]}},
            {"id":"blue","color":[0,0,1,1],"content":{"type":"rect","width":32,"height":8},"depth":{"z":0}}]})).unwrap();
    for backend in [Backend::Cpu, Backend::Gpu] {
        let mut renderer =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), backend).unwrap();
        let frame = renderer.render(&scene, 2).unwrap();
        // Four shutter midpoints put red in front; four put blue in front. No midpoint is a tie.
        assert_eq!(pixel(&frame, 16, 4), [188, 0, 188, 255]);
        if backend == Backend::Gpu {
            assert_eq!(renderer.gpu.as_ref().unwrap().readback_count(), 1);
            assert_eq!(renderer.gpu.as_ref().unwrap().temporal_sample_count(), 8);
        }
    }
}

fn particle_scene(start: u64, lifetime: u64, velocity: f64) -> Scene {
    serde_json::from_value(json!({"schema_version":10,"name":"particle exposure",
        "width":32,"height":8,"fps":{"numerator":60,"denominator":1},"duration_frames":8,
        "background":[0,0,0,1],"fonts":[],"output":{"temporal":motion(8,1)},
        "layers":[{"id":"spark","color":[1,1,1,1],"content":{"type":"particles","radius":2,
            "emitter":{"seed":9,"start_frame":start,"interval_frames":3,"burst_count":1,
                "lifetime_frames":lifetime,"emissions":1,"origin":[16,4],"position_spread":[0,0],
                "velocity_min":[velocity,0],"velocity_max":[velocity,0],"acceleration":[0,0]}}}]}))
    .unwrap()
}

#[test]
fn metal_particle_birth_and_death_inside_exposure_are_half_open_and_ballistics_are_fractional() {
    for scene in [particle_scene(2, 4, 0.), particle_scene(0, 2, 0.)] {
        for backend in [Backend::Cpu, Backend::Gpu] {
            let mut renderer =
                Renderer::new_with_inputs(&scene, RendererInputs::default(), backend).unwrap();
            // The stationary particle covers this full pixel in exactly four of eight samples.
            assert_eq!(
                pixel(&renderer.render(&scene, 2).unwrap(), 16, 4),
                [188, 188, 188, 255]
            );
        }
    }
    let scene = particle_scene(2, 4, 8.);
    let mut cpu =
        Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu).unwrap();
    let mut gpu =
        Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
    let a = cpu.render(&scene, 2).unwrap();
    let b = gpu.render(&scene, 2).unwrap();
    // Fractional live ages move the last post-birth sample to x19.5; floor(age)=0 would leave x20 black.
    assert!(pixel(&b, 20, 4)[0] > 70);
    for (a, b) in a.rgba.iter().zip(&b.rgba) {
        assert!(a.abs_diff(*b) <= 2);
    }
    assert_eq!(gpu.gpu.as_ref().unwrap().readback_count(), 1);
    assert_eq!(gpu.gpu.as_ref().unwrap().last_sample_count(), 8);
}

#[test]
fn metal_nested_liquid_mask_glass_and_dither_keep_float_sample_surfaces() {
    let lower = json!({"id":"lower","color":[0.2,0.4,0.8,0.7],"content":{"type":"rect","width":10,"height":16},
        "animations":[{"property":"x","keyframes":[{"frame":0,"value":0},{"frame":8,"value":6}]}]});
    let field = json!({"blobs":[{"center":[4,8],"radius":4,"animations":[{"property":"x","keyframes":[
        {"frame":0,"value":4},{"frame":8,"value":9}]}]},{"center":[11,8],"radius":3}],"smoothness":3,"soft_edge":1});
    let mask = json!({"content":{"type":"liquid_field","field":{"blobs":[{"center":[8,8],"radius":7}],"smoothness":0,"soft_edge":1}}});
    let liquid = json!({"id":"liquid","color":[0.3,0.8,0.4,0.8],"content":{"type":"liquid_field","field":field},
        "effects":[{"type":"bloom","threshold":0.2,"knee":0.1,"sigma":1,"intensity":0.4}],"mask":mask});
    let glass = json!({"id":"glass","color":[1,0,0,0.45],"content":{"type":"rect","width":12,"height":12,"radius":2},
        "transform":{"x":2,"y":2},"backdrop":{"sigma":1,"tint":[0.3,0.5,0.8,0.1],
            "refraction":{"amplitude_px":[1,0.5],"cell_size_px":5,"seed":21,"hold_frames":2,"edge":"clamp"}}});
    let instance = json!({"id":"owner","color":[1,1,1,1],"content":{"type":"composition","composition":"material"},
        "transform":{"x":8,"y":4,"opacity":0.7},"timeline":{"stages":[{"stagger_index":0,
            "mapping":{"start_frame":0,"delay_frames":0,"stagger_frames":0,"duration_frames":8,
                "iterations":1,"direction":"reverse"}}]}});
    let definition = json!({"id":"material","width":16,"height":16,"duration_frames":8,"background":[0,0,0,0],"layers":[lower,liquid,glass]});
    let scene:Scene=serde_json::from_value(json!({"schema_version":10,"name":"nested material exposure",
        "width":32,"height":24,"fps":{"numerator":60,"denominator":1},"duration_frames":8,"seed":913,
        "background":[0.03,0.06,0.09,0.6],"fonts":[],"layers":[instance],"compositions":[definition],
        "output":{"temporal":motion(8,1),"dither":{"type":"ordered_bayer8"}}})).unwrap();
    let mut cpu =
        Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu).unwrap();
    let mut gpu =
        Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
    let a = cpu.render(&scene, 2).unwrap();
    let b = gpu.render(&scene, 2).unwrap();
    let mut worst = 0f32;
    for (a, b) in a.rgba.chunks_exact(4).zip(b.rgba.chunks_exact(4)) {
        worst = worst.max(f32::from(a[3].abs_diff(b[3])));
        for c in 0..3 {
            worst = worst.max(
                (f32::from(a[c]) * f32::from(a[3]) / 255.
                    - f32::from(b[c]) * f32::from(b[3]) / 255.)
                    .abs(),
            );
        }
    }
    assert!(
        worst <= 2.1,
        "alpha-weighted nested material difference {worst}"
    );
    assert_eq!(gpu.gpu.as_ref().unwrap().readback_count(), 1);
    assert_eq!(gpu.gpu.as_ref().unwrap().last_sample_count(), 8);
    assert_eq!(gpu.gpu.as_ref().unwrap().temporal_bytes(), 32 * 24 * 16);
    let mut center = scene.clone();
    center.output.as_mut().unwrap().temporal = None;
    assert_ne!(b, gpu.render(&center, 2).unwrap());
}

#[test]
fn metal_named_rig_pose_motion_uses_fractional_fk_and_keeps_owner_mask_independent() {
    let mut value = serde_json::to_value(moving_scene(8, 1, [0., 0., 0., 1.], [1.; 4])).unwrap();
    value["layers"][0]["animations"] = json!([]);
    value["layers"][0]["rig_attachment"] = json!({"bone":"root","mask_space":"owner"});
    value["rig"] = json!({"bones":[{"id":"root","rest":{}}],
        "poses":[{"id":"a","bones":[{"bone":"root","delta":{"x":0}}]},
            {"id":"b","bones":[{"bone":"root","delta":{"x":64}}]}],"expressions":[],
        "playback":{"poses":[{"frame":0,"value":"a"},{"frame":8,"value":"b"}],"expressions":[]}});
    let mut scene: Scene = serde_json::from_value(value).unwrap();
    for backend in [Backend::Cpu, Backend::Gpu] {
        let mut renderer =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), backend).unwrap();
        let unmasked = renderer.render(&scene, 2).unwrap();
        for y in 0..8 {
            for x in 0..32 {
                let expected = srgb(coverage(x, y));
                assert!(pixel(&unmasked, x, y)[0].abs_diff(expected) <= 2);
            }
        }
        scene.layers[0].mask = Some(
            serde_json::from_value(json!({"content":{"type":"rect","width":2,"height":4},
            "transform":{"x":16,"y":1}}))
            .unwrap(),
        );
        let masked = renderer.render(&scene, 2).unwrap();
        // The static owner mask selects only x16/17. Inheriting the moving bone would put it near x32.
        for y in 0..8 {
            for x in 0..32 {
                let expected = if (16..18).contains(&x) && (1..5).contains(&y) {
                    188
                } else {
                    0
                };
                assert!(
                    pixel(&masked, x, y)[0].abs_diff(expected) <= 1,
                    "{backend:?} ({x},{y})"
                );
            }
        }
        scene.layers[0].mask = None;
        if backend == Backend::Gpu {
            assert_eq!(renderer.gpu.as_ref().unwrap().readback_count(), 2);
            assert_eq!(renderer.gpu.as_ref().unwrap().last_sample_count(), 8);
        }
    }
}

#[test]
fn metal_text_exposure_uses_root_cue_time_inside_a_reversed_child() {
    let words = json!({"id":"words","color":[0.3,0.2,0.1,1],"transform":{"x":8,"y":4},
        "content":{"type":"text","text":"HH","font":"body","size":32,"max_width":80},
        "text_motion":{"unit":"shaped_cluster"},"karaoke":{"clock":{"type":"root_audio_word_cues"},
            "bindings":[{"cue_index":0,"byte_start":0,"byte_end":2}],"mode":"step",
            "before_color":[0,0,1,0.5],"active_color":[0,1,0,0.5],"after_color":[1,1,0,0.5]}});
    let child = json!({"id":"child","width":96,"height":48,"duration_frames":8,"background":[0,0,0,0],"layers":[words]});
    let instance = json!({"id":"reverse","color":[1,1,1,1],"content":{"type":"composition","composition":"child"},
        "transform":{"opacity":0.5},"timeline":{"stages":[{"stagger_index":0,"mapping":{
            "start_frame":0,"delay_frames":0,"stagger_frames":0,"duration_frames":8,"iterations":1,"direction":"reverse"}}]}});
    let mut scene: Scene =
        serde_json::from_value(json!({"schema_version":10,"name":"root cue exposure",
        "width":96,"height":48,"fps":{"numerator":10,"denominator":1},"duration_frames":8,
        "background":[0,0,0,0],"fonts":[{"id":"body","path":"fonts/body.ttf","family":"Noto Sans"}],
        "output":{"temporal":motion(8,1)},"layers":[instance],"compositions":[child],
        "audio":{"sample_rate":48000,"channels":1,"assets":[],"tracks":[],"word_cues":[
            {"text":"HH","start_sample":9600,"end_sample":19200}]}}))
        .unwrap();
    let inputs = || {
        let mut inputs = RendererInputs::default();
        inputs.font_bytes.insert(
            "body".into(),
            std::sync::Arc::from(&include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf")[..]),
        );
        inputs
    };
    let mut cpu = Renderer::new_with_inputs(&scene, inputs(), Backend::Cpu).unwrap();
    let mut gpu = Renderer::new_with_inputs(&scene, inputs(), Backend::Gpu).unwrap();
    for moving in [false, true] {
        if moving {
            scene.compositions[0].layers[0]
                .text_motion
                .as_mut()
                .unwrap()
                .tracks = serde_json::from_value(json!([
                {"property":"x","keyframes":[{"frame":0,"value":0},{"frame":8,"value":32}]}]))
            .unwrap();
        }
        let a = cpu.render(&scene, 2).unwrap();
        let b = gpu.render(&scene, 2).unwrap();
        let strongest = b.rgba.chunks_exact(4).max_by_key(|p| p[3]).unwrap();
        // Root cue starts at frame2: four blue and four green samples average in linear light.
        // A child-local cue would be yellow because its reversed clock is around frame5.
        assert_eq!(strongest[0], 0);
        assert!(strongest[1].abs_diff(188) <= 1);
        assert!(strongest[2].abs_diff(188) <= 1);
        assert!(strongest[3].abs_diff(64) <= 1);
        let mut worst = 0f32;
        for (a, b) in a.rgba.chunks_exact(4).zip(b.rgba.chunks_exact(4)) {
            worst = worst.max(f32::from(a[3].abs_diff(b[3])));
            for c in 0..3 {
                worst = worst.max(
                    (f32::from(a[c]) * f32::from(a[3]) / 255.
                        - f32::from(b[c]) * f32::from(b[3]) / 255.)
                        .abs(),
                );
            }
        }
        assert!(
            worst <= 3.,
            "legacy-font alpha-weighted code difference {worst}"
        );
        assert_eq!(gpu.gpu.as_ref().unwrap().last_sample_count(), 8);
    }
    assert_eq!(gpu.gpu.as_ref().unwrap().readback_count(), 2);
}

#[test]
fn held_shutter_reuses_only_identical_subtrees_and_keeps_weight() {
    let mut doc = json!({
        "schema_version":rve_scene::SCHEMA_VERSION,"name":"held letter","width":64,"height":48,
        "fps":{"numerator":30,"denominator":1},"duration_frames":12,"seed":0,
        "background":[0.1,0.2,0.3,0.7],"fonts":[],"output":{"temporal":motion(8,1)},
        "layers":[{"id":"letter","color":[1,1,1,1],"content":{"type":"composition","composition":"page"}}],
        "compositions":[{"id":"page","width":64,"height":48,"duration_frames":12,"background":[0,0,0,0],
          "layers":[{"id":"paper","color":[0.9,0.7,0.3,0.8],"content":{"type":"rect","width":52,"height":41}},
          {"id":"stamp","start_frame":4,"end_frame":9,"color":[0.7,0.1,0.1,1],"content":{"type":"circle","radius":8},
          "transform":{"y":18},"animations":[{"property":"x","keyframes":[{"frame":0,"value":12},{"frame":5,"value":12},{"frame":7,"value":42}]}]}]}]
    });
    let parse = |v: &Value| rve_scene::parse_scene_bytes(&serde_json::to_vec(v).unwrap()).unwrap();
    let scene = parse(&doc);
    // Keep exactly the same paint but force the reference down the effect path.
    doc["compositions"][0]["layers"][0]["effects"] = json!([{"type":"blur","sigma":0.0}]);
    let baseline = parse(&doc);
    let make =
        || Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
    let mut gpu = make();
    let mut reference = make();
    for (f, reuses) in [(2, 7), (4, 6), (6, 0), (8, 7), (9, 6), (2, 7)] {
        let previous = gpu
            .gpu
            .as_ref()
            .map_or(0, |g| g.profile_counters()["held_sample_reuses"]);
        let actual = gpu.render(&scene, f).unwrap();
        let expected = reference.render(&baseline, f).unwrap();
        assert!(actual.rgba == expected.rgba, "frame {f}");
        let state = gpu.gpu.as_ref().unwrap();
        assert_eq!(state.last_sample_count(), 8);
        assert_eq!(
            state.profile_counters()["held_sample_reuses"] - previous,
            reuses,
            "frame {f}"
        );
        assert_eq!(
            reference.gpu.as_ref().unwrap().profile_counters()["held_sample_reuses"],
            0
        );
    }
}

#[test]
fn moving_plates_reuse_two_sources_without_ghosting_or_aliases() {
    let mut doc = json!({
        "schema_version":rve_scene::SCHEMA_VERSION,"name":"moving plates","width":64,"height":48,
        "fps":{"numerator":30,"denominator":1},"duration_frames":12,"seed":0,
        "background":[0.1,0.2,0.3,0.7],"fonts":[],"output":{"temporal":motion(8,1)},
        "layers":[],"compositions":[]
    });
    for (i, id) in ["a", "b", "c"].iter().enumerate() {
        doc["layers"].as_array_mut().unwrap().push(json!({
            "id":id,"color":[1,1,1,1],"content":{"type":"composition","composition":id},
            "transform":{"y":i*10},"animations":[{"property":"x","keyframes":[
                {"frame":0,"value":i*6},{"frame":10,"value":i*6+24}]}]
        }));
        doc["compositions"].as_array_mut().unwrap().push(json!({
            "id":id,"width":32,"height":24,"duration_frames":12,"background":[0,0,0,0],
            "layers":[{"id":"paper","color":[0.2+i as f32*0.3,0.7,0.3,0.8],"content":{"type":"rect","width":28,"height":21}},
            {"id":"stamp","start_frame":4,"end_frame":9,"color":[0.7,0.1,0.1,1],"content":{"type":"circle","radius":7},
            "transform":{"x":11,"y":12}}]
        }));
    }
    let parse = |v: &Value| rve_scene::parse_scene_bytes(&serde_json::to_vec(v).unwrap()).unwrap();
    let scene = parse(&doc);
    // A neutral root effect reserves scratch, disabling both snapshots.
    doc["layers"][0]["effects"] = json!([{"type":"blur","sigma":0.0}]);
    let baseline = parse(&doc);
    let make =
        || Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
    let mut gpu = make();
    let mut reference = make();
    let mut expected_hits = 0;
    for (frame, hits) in [(2, 14), (4, 0), (7, 14), (9, 0), (2, 14)] {
        let actual = gpu.render(&scene, frame).unwrap();
        let expected = reference.render(&baseline, frame).unwrap();
        assert!(actual.rgba == expected.rgba, "frame {frame}");
        expected_hits += hits;
        assert_eq!(
            gpu.gpu.as_ref().unwrap().profile_counters()["held_child_reuses"],
            expected_hits
        );
        assert_eq!(
            reference.gpu.as_ref().unwrap().profile_counters()["held_child_reuses"],
            0
        );
    }
}

#[test]
fn oversized_child_keeps_every_tap_in_the_exposure_or_redraws() {
    // Narrow rows, full rows, rotated zoom and an over-budget union respectively.
    for (w, h, x, y, scale, angle, hits) in [
        (160, 32, -61.25, 6.25, 1., 0., 7),
        (32, 160, 9.25, -43.5, 1., 0., 7),
        (160, 120, -67.75, -82.5, 2., 12., 7),
        (160, 120, -54.5, -37.25, 1., 0., 0),
    ] {
        let mut doc = json!({
            "schema_version":rve_scene::SCHEMA_VERSION,"name":"oversized plate","fonts":[],"width":64,"height":48,
            "fps":{"numerator":30,"denominator":1},"duration_frames":10,
            "background":[0.1,0.2,0.3,1],"output":{"temporal":motion(8,1)},
            "layers":[{"id":"front","color":[1,1,1,1],"content":{"type":"composition","composition":"screen"},
                "transform":{"y":y,"scale_x":scale,"scale_y":scale,"rotation_degrees":angle},
                "animations":[{"property":"x","keyframes":[{"frame":0,"value":x},{"frame":9,"value":x+45.}]}]}],
            "compositions":[{"id":"screen","width":w,"height":h,"duration_frames":10,
                "background":[0.2,0.5,0.7,0.8],"layers":[]}]
        });
        // Diagonal marks expose incorrect strides and subpixel sampling shifts.
        for n in 1..15 {
            doc["compositions"][0]["layers"]
                .as_array_mut()
                .unwrap()
                .push(json!({
                    "id":format!("dot{n}"),"color":[1,0.1,0.3,0.9],
                    "content":{"type":"circle","radius":3.5},
                    "transform":{"x":w*n/16,"y":h*n/16}
                }));
        }
        let parse =
            |v: &Value| rve_scene::parse_scene_bytes(&serde_json::to_vec(v).unwrap()).unwrap();
        let scene = parse(&doc);
        doc["layers"][0]["effects"] = json!([{"type":"blur","sigma":0.0}]);
        let full = parse(&doc);
        let make =
            |s| Renderer::new_with_inputs(s, RendererInputs::default(), Backend::Gpu).unwrap();
        let (mut cached, mut baseline) = (make(&scene), make(&full));
        for (i, f) in [2, 7, 2].into_iter().enumerate() {
            let actual = cached.render(&scene, f).unwrap();
            assert!(
                actual.rgba == baseline.render(&full, f).unwrap().rgba,
                "{w}×{h} zoom {scale} frame {f}"
            );
            assert_eq!(
                cached.gpu.as_ref().unwrap().profile_counters()["held_child_reuses"],
                (i as u64 + 1) * hits
            );
        }
    }
}

#[test]
fn caption_does_not_disable_held_artwork_or_overwrite_it() {
    let flag = |tip: u32| {
        json!({"type":"inline","path":{"fill_rule":"even_odd","commands":[
        {"type":"move","to":[4,4]},{"type":"line","to":[tip,12]},{"type":"line","to":[4,20]},{"type":"close"}]}})
    };
    let morph = json!({"target":flag(44),"keyframes":[
        {"frame":0,"progress":0.0},{"frame":3,"progress":0.0},
        {"frame":6,"progress":1.0},{"frame":8,"progress":1.0}]});
    let mut doc = json!({
        "schema_version":rve_scene::SCHEMA_VERSION,"name":"caption pass","width":96,"height":64,
        "fps":{"numerator":30,"denominator":1},"duration_frames":9,
        "background":[0.1,0.2,0.3,1],"output":{"temporal":motion(8,1)},
        "fonts":[{"id":"body","path":"fonts/body.ttf","family":"Noto Sans"}],
        "layers":[
            {"id":"front","content":{"type":"composition","composition":"vehicle"},"color":[1,1,1,1],
             "animations":[{"property":"x","keyframes":[{"frame":0,"value":0},{"frame":8,"value":48}]}]},
            {"id":"band","content":{"type":"rect","width":88,"height":24},"color":[0,0,0,0.6],"transform":{"x":4,"y":33}},
            {"id":"caption","start_frame":2,"end_frame":7,"content":{"type":"text","font":"body","text":"Dur","size":18,"max_width":72},
             "color":[1,1,1,1],"transform":{"x":20,"y":33}}
        ],
        "compositions":[{"id":"vehicle","width":48,"height":64,"duration_frames":9,"background":[0,0,0,0],
            "layers":[{"id":"post","content":{"type":"rect","width":18,"height":64},"color":[0.85,0.32,0.1,1]},
                {"id":"flag","color":[1,1,1,1],"content":{"type":"vector","shape":{
                    "fill":true,"source":flag(24),"morph":morph
                }}}]}]
    });
    let parse = |v: &Value| rve_scene::parse_scene_bytes(&serde_json::to_vec(v).unwrap()).unwrap();
    let scene = parse(&doc);
    // Reserve scratch with a visually neutral effect on the plate.
    doc["layers"][1]["effects"] = json!([{"type":"blur","sigma":0.0}]);
    let baseline = parse(&doc);
    let make = || {
        let mut inputs = RendererInputs::default();
        inputs.font_bytes.insert(
            "body".into(),
            std::sync::Arc::from(&include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf")[..]),
        );
        Renderer::new_with_inputs(&scene, inputs, Backend::Gpu).unwrap()
    };
    let (mut gpu, mut full) = (make(), make());
    // Exercise a static interval under the caption and both sides of the morph.
    let mut expected = 0;
    for f in [1, 2, 3, 4, 7, 5, 6, 1] {
        if matches!(f, 1 | 2 | 7) {
            expected += 7;
        }
        assert!(
            gpu.render(&scene, f).unwrap().rgba == full.render(&baseline, f).unwrap().rgba,
            "frame {f}"
        );
        assert_eq!(
            gpu.gpu.as_ref().unwrap().profile_counters()["held_child_reuses"],
            expected
        );
        assert_eq!(
            full.gpu.as_ref().unwrap().profile_counters()["held_child_reuses"],
            0
        );
    }
}

#[test]
fn flat_child_reuses_neutral_text_across_opacity_samples_and_overlapping_rows() {
    // Two different words occupy the same rows. Cache hits must follow the
    // glyph identity, and moving rows must invalidate only overlapping strips.
    let mut doc = json!({
        "schema_version":rve_scene::SCHEMA_VERSION,"name":"shutter strips","width":144,"height":144,
        "fps":{"numerator":30,"denominator":1},"duration_frames":10,"seed":0,
        "background":[0.1,0.2,0.3,0.7],"output":{"temporal":motion(8,1)},
        "fonts":[{"id":"body","path":"fonts/body.ttf","family":"Noto Sans"}],
        "layers":[{"id":"title","color":[1,1,1,1],"transform":{"opacity":0.7},
        "content":{"type":"composition","composition":"page"}}],
        "compositions":[{"id":"page","width":144,"height":144,"duration_frames":10,"background":[0.4,0.3,0.2,0.7],"layers":[]}]
    });
    for (i, word) in ["Type", "abc", "Ink"].iter().enumerate() {
        doc["compositions"][0]["layers"].as_array_mut().unwrap().push(json!({
            "id":format!("line{i}"),"color":[0.9,0.7,0.3,0.8],
            "transform":{"x":3.25,"y":if i==0 {6} else {82}},
            "content":{"type":"text","text":word,"font":"body","size":25,"max_width":130},
            "animations":[{"property":"opacity","keyframes":[{"frame":0,"value":0.1},{"frame":9,"value":1.0}]}]
        }));
    }
    let parse =
        |doc: &Value| rve_scene::parse_scene_bytes(&serde_json::to_vec(doc).unwrap()).unwrap();
    let scene = parse(&doc);
    doc["layers"][0]["effects"] = json!([{"type":"blur","sigma":0.0}]);
    let reference = parse(&doc);
    let make = || {
        let mut inputs = RendererInputs::default();
        inputs.font_bytes.insert(
            "body".into(),
            std::sync::Arc::from(&include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf")[..]),
        );
        Renderer::new_with_inputs(&scene, inputs, Backend::Gpu).unwrap()
    };
    let (mut fast, mut slow) = (make(), make());
    for f in [3, 7, 3] {
        assert!(fast.render(&scene, f).unwrap().rgba == slow.render(&reference, f).unwrap().rgba);
        let state = fast.gpu.as_ref().unwrap();
        assert!(
            state
                .spare_child
                .as_ref()
                .is_some_and(|c| c.text_rows.is_none())
        );
        assert_eq!(state.last_sample_count(), 8);
    }
    let gpu = fast.gpu.as_ref().unwrap();
    assert_eq!(gpu.profile_counters()["child_pool_hits"], 23);
    assert_eq!(gpu.profile_counters()["text_row_hits"], 21);
    assert!(gpu.profile_counters()["text_pixels_skipped"] > 0);
    assert_eq!(gpu.child_target_allocations(), 1);
    // Switching to an effects graph evicts the retained flat child.
    fast.render(&reference, 4).unwrap();
    assert!(fast.gpu.as_ref().unwrap().spare_child.is_none());

    // Move a page through both viewport edges. A neutral root effect forces
    // the reference through the full uncropped path on every shutter sample.
    doc["layers"][0].as_object_mut().unwrap().remove("effects");
    doc["layers"][0]["transform"]["y"] = json!(-7.25);
    doc["layers"][0]["animations"] = json!([{"property":"x","keyframes":[
        {"frame":0,"value":-176.5},{"frame":9,"value":168.25}]}]);
    doc["compositions"][0]["layers"]
        .as_array_mut()
        .unwrap()
        .insert(
            0,
            json!({"id":"plate","color":[0.9,0.7,0.3,0.8],
               "content":{"type":"rect","width":137,"height":127,"radius":3}}),
        );
    for (frame, width) in [(0, 137), (3, 137), (3, 45), (7, 45), (9, 137), (3, 137)] {
        doc["compositions"][0]["layers"][0]["content"]["width"] = json!(width);
        let mut full = doc.clone();
        full["layers"][0]["effects"] = json!([{"type":"blur","sigma":0.0}]);
        assert_eq!(
            fast.render(&parse(&doc), frame).unwrap(),
            slow.render(&parse(&full), frame).unwrap()
        );
    }
    let counters = fast.gpu_profile_counters();
    assert!(counters["clipped_child_pixels"] >= 144 * 144 * 8);
    assert!(counters["backdrop_hits"] > 0);
    assert!(counters["backdrop_stores"] >= 3);
}

#[test]
fn visibility_pairs_preserve_rotated_edges_holes_and_order() {
    let mut doc = json!({
        "schema_version":rve_scene::SCHEMA_VERSION,"name":"page visibility","width":113,"height":89,
        "fps":{"numerator":30,"denominator":1},"duration_frames":12,"seed":0,
        "background":[0.1,0.2,0.3,0.7],"fonts":[],"output":{"temporal":motion(8,1)},
        "layers":[],"compositions":[]
    });
    for (i, id) in ["rear", "middle", "screen", "top"].iter().enumerate() {
        doc["layers"].as_array_mut().unwrap().push(json!({
            "id":id,"content":{"type":"composition","composition":id},
            "color":[0.8,0.9,1,1],"transform":{"y":i*3,"rotation_degrees":(i as f32-1.)*8.25,"scale_x":1.17,"scale_y":0.93},
            "animations":[{"property":"x","keyframes":[{"frame":0,"value":-20.4},{"frame":10,"value":39.8}]}]
        }));
        doc["compositions"].as_array_mut().unwrap().push(json!({
            "id":id,"width":84,"height":71,"duration_frames":12,"background":[0,0,0,0],
            "layers":[{"id":"disk","content":{"type":"circle","radius":29.3},"color":[0.7,0.28,0.1+i as f32*0.2,1],
                "transform":{"x":31,"y":33}},
                {"id":"paper","content":{"type":"rect","width":59.5,"height":42.75,"radius":5.25},
                "color":[0.2,0.5,0.8,0.47],"transform":{"x":21.5,"y":14.2}}]
        }));
    }
    let parse = |v: &Value| rve_scene::parse_scene_bytes(&serde_json::to_vec(v).unwrap()).unwrap();
    let make = || {
        Renderer::new_with_inputs(&parse(&doc), RendererInputs::default(), Backend::Gpu).unwrap()
    };
    let (mut fused, mut full) = (make(), make());
    full.gpu.as_mut().unwrap().disable_visibility_pairs = true;
    for step in 0..5 {
        match step {
            // Reach both held slots as well as mixed held and live sources.
            1 => {
                doc["compositions"][0]["layers"][0]["animations"] = json!([{"property":"x","keyframes":[{"frame":0,"value":12.1},{"frame":10,"value":44.7}]}])
            }
            2 => doc["layers"].as_array_mut().unwrap().reverse(),
            3 => doc["layers"][1]["transform"]["opacity"] = json!(0.999),
            4 => {
                doc.as_object_mut().unwrap().remove("output");
            }
            _ => {}
        }
        let a = parse(&doc);
        let before = fused.gpu_profile_counters()["visibility_pairs"];
        for frame in [1, 8, 3] {
            let actual = fused.render(&a, frame).unwrap();
            let expected = full.render(&a, frame).unwrap();
            let mismatches = actual
                .rgba
                .iter()
                .zip(&expected.rgba)
                .enumerate()
                .filter(|(_, (a, b))| a != b)
                .map(|(i, (&a, &b))| (i, a, b))
                .collect::<Vec<_>>();
            assert!(
                mismatches.is_empty(),
                "edit {step}, frame {frame}, {} different bytes, first {:?}, max {:?}",
                mismatches.len(),
                mismatches.first(),
                mismatches.iter().map(|(_, a, b)| a.abs_diff(*b)).max()
            );
        }
        let pairs = fused.gpu_profile_counters()["visibility_pairs"] - before;
        if step == 4 {
            // One faded foreground is ineligible. The other adjacent pair remains.
            assert_eq!(pairs, 3);
        } else {
            assert!(pairs >= 6);
        }
        assert_eq!(full.gpu_profile_counters()["visibility_pairs"], 0);
    }
}
